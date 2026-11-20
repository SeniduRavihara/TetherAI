slint::include_modules!();

use slint::{Model, ModelRc, VecModel};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tether_agy::{AgentEvent, AgyRunner, RunRequest};
use tether_core::config::{
    AppConfig, DeviceConfig, FirebaseConfig, LimitsConfig, PreviewConfig, ProjectConfig,
    SandboxConfig,
};
use tether_core::session::{is_new_chat_instruction, list_recent_chats, ProjectSession, SessionStore};
use tether_core::system_prompt::SystemPromptBuilder;
use tether_git::GitManager;
use tether_sandbox::{SandboxBuilder, SandboxOptions};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::Level;
use tracing_subscriber::FmtSubscriber;
use uuid::Uuid;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let subscriber = FmtSubscriber::builder()
        .with_max_level(Level::INFO)
        .with_target(false)
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);

    let app = AppWindow::new()?;
    let config = AppConfig::load_default().unwrap_or_else(|_| load_default_config());
    let session_store = Arc::new(SessionStore::default_store());

    // 1. Initialize active chat badge for default project (test-repo)
    let initial_session = session_store.get("test-repo");
    let initial_chat_id = initial_session
        .as_ref()
        .and_then(|s| s.conversation_id.clone())
        .map(|c| if c.len() > 14 { format!("{}…", &c[..12]) } else { c })
        .unwrap_or_else(|| "New Chat (fresh)".to_string());
    app.set_active_chat_id(initial_chat_id.into());

    // 2. Load Initial Antigravity Chats and Git Branches
    load_and_set_chats(&app.as_weak());
    load_and_set_branches(&app.as_weak(), &config, "test-repo");

    // 3. Selftest callback
    let app_weak = app.as_weak();
    let cfg_clone = config.clone();
    app.on_trigger_selftest(move || {
        let app_weak = app_weak.clone();
        let cfg = cfg_clone.clone();

        tokio::spawn(async move {
            let temp_dir = tempfile::tempdir();
            let Ok(dir) = temp_dir else { return; };
            let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

            let opts = SandboxOptions {
                worktree_path: dir.path().to_path_buf(),
                agy_bin: cfg.agy.binary.clone(),
                gemini_dir: PathBuf::from("/home/senu/.gemini"),
                dbus_bus_path: dbus_bus,
                toolchain_binds: vec![PathBuf::from("/home/senu/.cargo")],
                memory_max: "4G".into(),
                tasks_max: 512,
                timeout_secs: 60,
            };

            let res = SandboxBuilder::run_selftest(&opts).await;
            let status_msg = match res {
                Ok(_) => "✅ All sandbox boundaries verified: ~/.ssh blocked, host root protected, worktree writable.".to_string(),
                Err(e) => format!("❌ Sandbox selftest failed: {e}"),
            };

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = app_weak.upgrade() {
                    ui.set_selftest_status(status_msg.into());
                }
            });
        });
    });

    // 4. Select Project callback
    let app_weak_select = app.as_weak();
    let store_select = session_store.clone();
    let cfg_select = config.clone();
    app.on_select_project(move |proj_name| {
        let proj_str = proj_name.to_string();
        let sess = store_select.get(&proj_str);
        let chat_id = sess
            .as_ref()
            .and_then(|s| s.conversation_id.clone())
            .map(|c| if c.len() > 14 { format!("{}…", &c[..12]) } else { c })
            .unwrap_or_else(|| "New Chat (fresh)".to_string());
        if let Some(ui) = app_weak_select.upgrade() {
            ui.set_active_chat_id(chat_id.into());
        }
        load_and_set_branches(&app_weak_select, &cfg_select, &proj_str);
    });

    // 5. New Chat callback
    let app_weak_new_chat = app.as_weak();
    let store_new_chat = session_store.clone();
    app.on_trigger_new_chat(move |proj_name| {
        let proj_str = proj_name.to_string();
        let _ = store_new_chat.reset(&proj_str);
        if let Some(ui) = app_weak_new_chat.upgrade() {
            ui.set_active_chat_id("New Chat (fresh)".into());
            let current = ui.get_console_logs();
            let msg = format!(
                "\n[SESSION] Started new chat for [{}]. Previous conversation reset. Next run will create a fresh Antigravity session.\n",
                proj_str
            );
            ui.set_console_logs(format!("{}{}", current, msg).into());
        }
    });

    // 6. Refresh Chats callback
    let app_weak_ref_chats = app.as_weak();
    app.on_refresh_chats(move || {
        load_and_set_chats(&app_weak_ref_chats);
    });

    // 7. Refresh Branches callback
    let app_weak_ref_branches = app.as_weak();
    let cfg_ref_branches = config.clone();
    app.on_refresh_branches(move || {
        let proj_name = if let Some(ui) = app_weak_ref_branches.upgrade() {
            ui.get_selected_project().to_string()
        } else {
            "test-repo".to_string()
        };
        load_and_set_branches(&app_weak_ref_branches, &cfg_ref_branches, &proj_name);
    });

    // 8. Resume Chat callback
    let app_weak_resume = app.as_weak();
    let store_resume = session_store.clone();
    app.on_resume_chat(move |proj_name, conv_id| {
        let proj_str = proj_name.to_string();
        let conv_str = conv_id.to_string();
        let mut session = store_resume
            .get(&proj_str)
            .unwrap_or_else(|| ProjectSession::new(&proj_str, "main"));
        session.conversation_id = Some(conv_str.clone());
        session.updated_at = chrono::Utc::now().to_rfc3339();
        let _ = store_resume.save(&session);

        if let Some(ui) = app_weak_resume.upgrade() {
            let short_id = if conv_str.len() > 14 { format!("{}…", &conv_str[..12]) } else { conv_str.clone() };
            ui.set_active_chat_id(short_id.into());
            let cur = ui.get_console_logs();
            ui.set_console_logs(format!(
                "{}\n[SESSION RESUMED] Active Antigravity chat for [{}] set to: {}\nNext sandbox run will continue inside this chat context.\n",
                cur, proj_str, conv_str
            ).into());
        }
    });

    // 9. Checkout / Select Base Branch callback
    let app_weak_checkout = app.as_weak();
    let store_checkout = session_store.clone();
    app.on_checkout_branch(move |proj_name, branch_name| {
        let proj_str = proj_name.to_string();
        let branch_str = branch_name.to_string();
        let mut session = store_checkout
            .get(&proj_str)
            .unwrap_or_else(|| ProjectSession::new(&proj_str, &branch_str));
        session.branch = branch_str.clone();
        let _ = store_checkout.save(&session);

        if let Some(ui) = app_weak_checkout.upgrade() {
            ui.set_base_branch_override(branch_str.clone().into());
            let cur = ui.get_console_logs();
            ui.set_console_logs(format!(
                "{}\n[BRANCH BASE] Set starting branch for [{}] to: {}\nNext execution will branch directly off this commit.\n",
                cur, proj_str, branch_str
            ).into());
        }
    });

    // 10. Select Graph Commit callback
    let app_weak_graph = app.as_weak();
    let cfg_graph = config.clone();
    app.on_select_graph_commit(move |idx| {
        let idx = idx as usize;
        let Some(ui) = app_weak_graph.upgrade() else { return; };
        let proj_name = ui.get_selected_project().to_string();
        let Some(proj) = cfg_graph.get_project(&proj_name).cloned() else { return; };
        let nodes = ui.get_graph_nodes();
        if let Some(node) = nodes.row_data(idx) {
            let sha = node.sha.to_string();
            let app_weak = app_weak_graph.clone();
            tokio::spawn(async move {
                if let Ok((stat, diff)) = GitManager::get_commit_diff(&proj.repo, &sha).await {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = app_weak.upgrade() {
                            let mut nodes_vec: Vec<GraphCommitItem> = ui.get_graph_nodes().iter().collect();
                            if idx < nodes_vec.len() {
                                nodes_vec[idx].diff_stat = stat.into();
                                nodes_vec[idx].diff_preview = diff.into();
                                ui.set_graph_nodes(ModelRc::new(VecModel::from(nodes_vec)));
                            }
                        }
                    });
                }
            });
        }
    });

    // 10. Run Job callback
    let app_weak_run = app.as_weak();
    let cfg_clone2 = config.clone();
    let store_run = session_store.clone();

    app.on_trigger_run(move |proj_name, prompt| {
        let app_weak = app_weak_run.clone();
        let cfg = cfg_clone2.clone();
        let store = store_run.clone();
        let proj_name_str = proj_name.to_string();
        let prompt_str = prompt.to_string();

        let is_new_chat = is_new_chat_instruction(&prompt_str);

        if let Some(ui) = app_weak.upgrade() {
            ui.set_is_running(true);
            if is_new_chat {
                let _ = store.reset(&proj_name_str);
                ui.set_active_chat_id("New Chat (fresh)".into());
            }
            let current = ui.get_console_logs();
            let banner = format!(
                "\n--- Starting Job for [{}] ---\nPrompt: {}{}\n",
                proj_name_str,
                prompt_str,
                if is_new_chat { " [RESET CHAT REQUESTED]" } else { "" }
            );
            ui.set_console_logs(format!("{}{}", current, banner).into());
        }

        tokio::spawn(async move {
            let proj = match cfg.get_project(&proj_name_str) {
                Some(p) => p.clone(),
                None => {
                    let _ = slint::invoke_from_event_loop({
                        let app_weak = app_weak.clone();
                        move || {
                            if let Some(ui) = app_weak.upgrade() {
                                ui.set_is_running(false);
                            }
                        }
                    });
                    return;
                }
            };

            // Check existing session for persistent conversation
            let existing_session = if is_new_chat {
                None
            } else {
                store.get(&proj_name_str)
            };

            let conv_id = existing_session.as_ref().and_then(|s| s.conversation_id.clone());
            let base_ref = existing_session
                .as_ref()
                .and_then(|s| s.last_commit.as_deref().or(Some(s.branch.as_str())))
                .unwrap_or(&proj.base_branch);

            let job_id = Uuid::new_v4().to_string();
            let branch_name = format!("tether/{}", job_id);
            let worktree_path = cfg.sandbox.jobs_dir.join(&job_id);

            // Create worktree from previous session commit or base branch
            if let Err(_e) = GitManager::create_worktree(&proj.repo, &worktree_path, &branch_name, base_ref).await {
                let _ = GitManager::create_worktree(&proj.repo, &worktree_path, &branch_name, &proj.base_branch).await;
            }

            // Inject System Prompt & Predefined Commands into worktree
            let _ = SystemPromptBuilder::inject_into_worktree(&worktree_path, &proj_name_str, &proj, &cfg);

            let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(100);
            let cancel = CancellationToken::new();

            // Stream events to UI
            let app_weak_logger = app_weak.clone();
            let logger = tokio::spawn(async move {
                while let Some(event) = event_rx.recv().await {
                    let log_line = match event {
                        AgentEvent::TextDelta { delta } => delta,
                        AgentEvent::ToolCall { tool_name, .. } => {
                            format!("\n[TOOL CALL] {}\n", tool_name)
                        }
                        AgentEvent::StepDone {
                            step_index,
                            duration_seconds,
                            usage,
                        } => {
                            let dur = duration_seconds.unwrap_or(0.0);
                            let toks = usage.map(|u| u.total_tokens).unwrap_or(0);
                            format!(
                                "\n[STEP {}] Done in {:.1}s ({} tokens)\n",
                                step_index, dur, toks
                            )
                        }
                        AgentEvent::Result { status, .. } => {
                            format!("\n[FINISHED] Status: {}\n", status)
                        }
                        AgentEvent::AuthRequired => {
                            "\n[ERROR] Authentication required\n".to_string()
                        }
                        _ => String::new(),
                    };

                    if !log_line.is_empty() {
                        let app_weak = app_weak_logger.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = app_weak.upgrade() {
                                let cur = ui.get_console_logs();
                                ui.set_console_logs(format!("{}{}", cur, log_line).into());
                            }
                        });
                    }
                }
            });

            // Sandbox execution
            let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

            let sandbox_opts = SandboxOptions {
                worktree_path: worktree_path.clone(),
                agy_bin: cfg.agy.binary.clone(),
                gemini_dir: PathBuf::from("/home/senu/.gemini"),
                dbus_bus_path: dbus_bus,
                toolchain_binds: proj.toolchain_binds.clone(),
                memory_max: proj.memory_max.clone(),
                tasks_max: 512,
                timeout_secs: 900,
            };

            let runner = AgyRunner::new(cfg.agy.binary.clone());
            let req = RunRequest {
                prompt: prompt_str.clone(),
                working_dir: worktree_path.clone(),
                conversation_id: conv_id,
                model: None,
                effort: Some("medium".into()),
                timeout_secs: 900,
            };

            let agy_args = runner.build_args(&req);
            let mut sandboxed_cmd_args = vec!["/home/senu/.local/bin/agy".to_string()];
            sandboxed_cmd_args.extend(agy_args);

            let cmd = SandboxBuilder::build_bwrap_command(&sandbox_opts, &sandboxed_cmd_args);
            let outcome = runner.run_with_command(cmd, req, event_tx, cancel).await;
            let _ = logger.await;

            let diff_stat = GitManager::get_diff_stat(&worktree_path, &proj.base_branch)
                .await
                .unwrap_or_default();

            let tokens_used = outcome
                .as_ref()
                .ok()
                .and_then(|o| o.usage.as_ref())
                .map(|u| u.total_tokens)
                .unwrap_or(0);
            let final_status = outcome
                .as_ref()
                .map(|o| o.status.clone())
                .unwrap_or_else(|_| "FAILED".to_string());

            // Handle session persistence and new chat command response
            let outcome_ok = outcome.as_ref().ok();
            let new_conv_id = outcome_ok.and_then(|o| o.conversation_id.clone());
            let action_cmd = outcome_ok.and_then(|o| o.action_command.clone());
            let head_commit = GitManager::get_head_commit(&worktree_path).await.ok();

            if action_cmd.as_deref() == Some("NEW_CHAT") {
                let _ = store.reset(&proj_name_str);
                let app_weak_act = app_weak.clone();
                let proj_name_clone = proj_name_str.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = app_weak_act.upgrade() {
                        ui.set_active_chat_id("New Chat (fresh)".into());
                        let cur = ui.get_console_logs();
                        ui.set_console_logs(format!(
                            "{}\n[COMMAND EXECUTED] Agent triggered [ACTION:NEW_CHAT]. Project [{}] session reset.\n",
                            cur, proj_name_clone
                        ).into());
                    }
                });
            } else if let Some(ref cid) = new_conv_id {
                let mut session = existing_session.unwrap_or_else(|| ProjectSession::new(&proj_name_str, &branch_name));
                session.conversation_id = Some(cid.clone());
                session.branch = branch_name.clone();
                session.last_commit = head_commit;
                session.last_job_id = Some(job_id[..8].to_string());
                session.updated_at = chrono::Utc::now().to_rfc3339();
                let _ = store.save(&session);

                let cid_clone = cid.clone();
                let app_weak_cid = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = app_weak_cid.upgrade() {
                        let short_id = if cid_clone.len() > 14 { format!("{}…", &cid_clone[..12]) } else { cid_clone };
                        ui.set_active_chat_id(short_id.into());
                    }
                });
            }

            let app_weak_final = app_weak.clone();
            let cfg_final = cfg.clone();
            let proj_name_final = proj_name_str.clone();

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = app_weak_final.upgrade() {
                    ui.set_is_running(false);
                    let mut list: Vec<JobItem> = ui.get_jobs_list().iter().collect();
                    list.insert(
                        0,
                        JobItem {
                            id: job_id[..8].into(),
                            project: proj_name_str.into(),
                            prompt: prompt_str.into(),
                            status: final_status.into(),
                            branch: branch_name.into(),
                            files_changed: diff_stat.files_changed as i32,
                            tokens: tokens_used as i32,
                            time: "Just now".into(),
                        },
                    );
                    ui.set_jobs_list(ModelRc::new(VecModel::from(list)));
                }
            });

            // Automatically refresh chats and branches lists
            load_and_set_chats(&app_weak);
            load_and_set_branches(&app_weak, &cfg_final, &proj_name_final);
        });
    });

    app.run()?;
    Ok(())
}

fn clean_single_line(s: &str, max_len: usize) -> String {
    let clean: String = s
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean.chars().count() > max_len {
        let truncated: String = clean.chars().take(max_len).collect();
        format!("{truncated}…")
    } else {
        clean
    }
}

fn get_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    if parts.len() >= 2 {
        let first = parts[0].chars().next().unwrap_or('?');
        let last = parts[1].chars().next().unwrap_or('?');
        format!("{}{}", first.to_ascii_uppercase(), last.to_ascii_uppercase())
    } else if let Some(first) = name.chars().next() {
        if name.chars().count() >= 2 {
            let second = name.chars().nth(1).unwrap_or(' ');
            format!("{}{}", first.to_ascii_uppercase(), second.to_ascii_uppercase())
        } else {
            first.to_ascii_uppercase().to_string()
        }
    } else {
        "??".to_string()
    }
}

fn load_and_set_chats(app_weak: &slint::Weak<AppWindow>) {
    let recent = list_recent_chats(40);
    let items: Vec<ChatItem> = recent
        .into_iter()
        .map(|c| {
            let snippet = clean_single_line(&c.prompt, 85);
            ChatItem {
                id: c.id.into(),
                short_id: c.short_id.into(),
                project: c.project.into(),
                branch: c.branch.into(),
                model: c.model.into(),
                prompt: c.prompt.into(),
                snippet: snippet.into(),
                status: c.status.into(),
                turns: c.turns as i32,
                tokens: c.tokens as i32,
                created_at: c.created_at.into(),
            }
        })
        .collect();

    let app_weak = app_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = app_weak.upgrade() {
            ui.set_chats_list(ModelRc::new(VecModel::from(items)));
        }
    });
}

fn load_and_set_branches(app_weak: &slint::Weak<AppWindow>, config: &AppConfig, project_name: &str) {
    let Some(proj) = config.get_project(project_name).cloned() else { return; };
    let app_weak = app_weak.clone();

    tokio::spawn(async move {
        // 1. Fetch branch list
        if let Ok((branches, graph)) = GitManager::get_branches_and_graph(&proj.repo, &proj.base_branch).await {
            let items: Vec<BranchItem> = branches
                .into_iter()
                .map(|b| {
                    let commit_msg = clean_single_line(&b.commit_msg, 75);
                    BranchItem {
                        name: b.name.into(),
                        short_sha: b.short_sha.into(),
                        author: b.author.into(),
                        time_ago: b.time_ago.into(),
                        commit_msg: commit_msg.into(),
                        is_base: b.is_base,
                        has_worktree: b.has_worktree,
                        worktree_path: b.worktree_path.into(),
                        diff_summary: b.diff_summary.into(),
                        diff_preview: b.diff_preview.into(),
                        tree_node: b.tree_node.into(),
                    }
                })
                .collect();

            let app_weak_br = app_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = app_weak_br.upgrade() {
                    ui.set_branches_list(ModelRc::new(VecModel::from(items)));
                    ui.set_git_graph_text(graph.into());
                }
            });
        }

        // 2. Fetch visual DAG git graph nodes (matches VS Code Git Graph)
        if let Ok(graph_nodes) = GitManager::get_visual_git_graph(&proj.repo, 60).await {
            let graph_items: Vec<GraphCommitItem> = graph_nodes
                .into_iter()
                .map(|n| {
                    let initials = get_initials(&n.author);
                    let connector_target = if n.has_merge_from >= 0 {
                        Some(n.has_merge_from)
                    } else if n.has_fork_to >= 0 {
                        Some(n.has_fork_to)
                    } else {
                        None
                    };

                    let (has_connector, connector_x, connector_w) = if let Some(target) = connector_target {
                        let c1 = n.col.min(target);
                        let c2 = n.col.max(target);
                        let x = 10 + c1 * 14;
                        let w = (c2 - c1) * 14;
                        (true, x, w)
                    } else {
                        (false, 0, 0)
                    };

                    GraphCommitItem {
                        sha: n.sha.into(),
                        short_sha: n.short_sha.into(),
                        author: n.author.into(),
                        author_initials: initials.into(),
                        time_ago: n.time_ago.into(),
                        message: n.message.into(),
                        ref_badge: n.ref_badge.into(),
                        branches_count: n.branches_count,
                        all_branches: n.all_branches.into(),
                        is_head: n.is_head,
                        is_merge: n.is_merge,
                        track_col: n.col,
                        color_idx: n.color_idx,
                        track0: (n.tracks_mask & 1) != 0,
                        track1: (n.tracks_mask & 2) != 0,
                        track2: (n.tracks_mask & 4) != 0,
                        track3: (n.tracks_mask & 8) != 0,
                        track4: (n.tracks_mask & 16) != 0,
                        has_connector,
                        connector_x,
                        connector_w,
                        diff_stat: n.diff_stat.into(),
                        diff_preview: n.diff_preview.into(),
                    }
                })
                .collect();

            let app_weak_gr = app_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = app_weak_gr.upgrade() {
                    ui.set_graph_nodes(ModelRc::new(VecModel::from(graph_items)));
                }
            });
        }
    });
}

fn load_default_config() -> AppConfig {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());
    let mut projects = HashMap::new();

    projects.insert(
        "test-repo".into(),
        ProjectConfig {
            repo: PathBuf::from(&home).join("PROJECTS/tether-test-repo"),
            base_branch: "main".into(),
            toolchain_binds: vec![PathBuf::from(&home).join(".cargo")],
            install_cmd: None,
            dev_cmd: Some("python3 -m http.server {PORT} --bind 0.0.0.0".into()),
            healthcheck_url: Some("http://localhost:{PORT}".into()),
            screenshot_paths: vec!["/".into()],
            memory_max: "4G".into(),
            timeout_min: 15,
            env_template: None,
        },
    );

    AppConfig {
        device: DeviceConfig {
            id: "fedora-workstation".into(),
            owner_uid: "test-owner-uid".into(),
        },
        firebase: FirebaseConfig {
            project_id: "tetherai-d4dfd".into(),
            service_account_key: PathBuf::from(&home).join(".config/tether/service-account.json"),
            heartbeat_secs: 30,
        },
        agy: tether_core::config::AgyConfig::default(),
        limits: LimitsConfig::default(),
        sandbox: SandboxConfig {
            backend: "bwrap".into(),
            jobs_dir: PathBuf::from(&home).join(".local/share/tether/jobs"),
            retention_hours: 24,
            network: "shared".into(),
        },
        preview: PreviewConfig::default(),
        projects,
    }
}
