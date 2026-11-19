slint::include_modules!();

use slint::{Model, ModelRc, VecModel};
use std::collections::HashMap;
use std::path::PathBuf;
use tether_agy::{AgentEvent, AgyRunner, RunRequest};
use tether_core::config::{
    AppConfig, DeviceConfig, FirebaseConfig, LimitsConfig, PreviewConfig, ProjectConfig,
    SandboxConfig,
};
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
    let config = load_default_config();

    // 1. Selftest callback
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

    // 2. Run Job callback
    let app_weak = app.as_weak();
    let cfg_clone2 = config.clone();
    app.on_trigger_run(move |proj_name, prompt| {
        let app_weak = app_weak.clone();
        let cfg = cfg_clone2.clone();
        let proj_name_str = proj_name.to_string();
        let prompt_str = prompt.to_string();

        if let Some(ui) = app_weak.upgrade() {
            ui.set_is_running(true);
            let current = ui.get_console_logs();
            let banner = format!(
                "\n--- Starting Job for [{}] ---\nPrompt: {}\n",
                proj_name_str, prompt_str
            );
            ui.set_console_logs(format!("{}{}", current, banner).into());
        }

        tokio::spawn(async move {
            let proj = match cfg.projects.get(&proj_name_str) {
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

            let job_id = Uuid::new_v4().to_string();
            let branch_name = format!("tether/{}", job_id);
            let worktree_path = cfg.sandbox.jobs_dir.join(&job_id);

            // Create worktree
            let _ = GitManager::create_worktree(
                &proj.repo,
                &worktree_path,
                &branch_name,
                &proj.base_branch,
            )
            .await;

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
                conversation_id: None,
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

            let app_weak_final = app_weak.clone();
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
        });
    });

    app.run()?;
    Ok(())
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
            dev_cmd: None,
            healthcheck_url: None,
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
            project_id: "tether-ai".into(),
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
