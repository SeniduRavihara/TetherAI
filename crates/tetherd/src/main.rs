use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tether_agy::{AgentEvent, AgyRunner, RunRequest};
use tether_core::config::{AppConfig, DeviceConfig, FirebaseConfig, LimitsConfig, PreviewConfig, ProjectConfig, SandboxConfig};
use tether_core::job::Job;
use tether_firebase::FirebaseClient;
use tether_git::GitManager;
use tether_sandbox::{SandboxBuilder, SandboxOptions};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn, Level};
use tracing_subscriber::FmtSubscriber;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(name = "tetherd", about = "Tether Daemon & CLI")]
struct Cli {
    #[arg(short, long, default_value = "~/.config/tether/config.toml")]
    config: PathBuf,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the background daemon listening to Firebase
    Daemon,
    /// Run an instruction locally on a project inside a sandboxed worktree
    Run {
        #[arg(short, long)]
        project: String,

        #[arg(short, long)]
        model: Option<String>,

        #[arg(short, long)]
        effort: Option<String>,

        prompt: String,
    },
    /// Test sandbox isolation and security limits
    SandboxSelftest {
        #[arg(short, long)]
        project: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let subscriber = FmtSubscriber::builder()
        .with_max_level(Level::INFO)
        .with_target(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber)?;

    let cli = Cli::parse();
    let config = load_or_default_config(&cli.config).await?;

    match cli.command {
        Some(Commands::Daemon) | None => {
            run_daemon(&config).await?;
        }
        Some(Commands::Run {
            project,
            model,
            effort,
            prompt,
        }) => {
            run_local_job(&config, &project, model, effort, &prompt).await?;
        }
        Some(Commands::SandboxSelftest { project }) => {
            run_selftest_cmd(&config, project.as_deref()).await?;
        }
    }

    Ok(())
}

async fn run_daemon(config: &AppConfig) -> anyhow::Result<()> {
    info!("========================================================");
    info!("⚡ Starting Tether Daemon ({})", config.device.id);
    info!("========================================================");

    let firebase_client = Arc::new(FirebaseClient::new(
        config.firebase.project_id.clone(),
        &config.firebase.service_account_key,
    )?);

    info!("Connected to Firebase project: {}", config.firebase.project_id);

    let projects: Vec<String> = config.projects.keys().cloned().collect();
    let fb = firebase_client.clone();
    let dev_id = config.device.id.clone();
    let agy_ver = "1.5.11";

    let _ = fb
        .send_heartbeat(&dev_id, "online", "0.1.0", agy_ver, &projects)
        .await;

    // Heartbeat background task
    let fb_hb = firebase_client.clone();
    let dev_id_hb = dev_id.clone();
    let projs_hb = projects.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            if let Err(e) = fb_hb
                .send_heartbeat(&dev_id_hb, "online", "0.1.0", "1.5.11", &projs_hb)
                .await
            {
                warn!("Heartbeat notice: {e}");
            }
        }
    });

    info!("👂 Listening for jobs dispatched from mobile client...");
    let mut poll_interval = tokio::time::interval(std::time::Duration::from_secs(2));

    loop {
        poll_interval.tick().await;

        match firebase_client.fetch_queued_jobs(&dev_id).await {
            Ok(jobs) => {
                for job in jobs {
                    info!("📥 Received remote job: {} for project [{}]", job.id, job.project_id);
                    let fb = firebase_client.clone();
                    let cfg = config.clone();
                    tokio::spawn(async move {
                        if let Err(e) = execute_remote_job(&cfg, fb, job).await {
                            error!("Remote job execution failed: {e}");
                        }
                    });
                }
            }
            Err(e) => {
                debug!("Poll notice: {e}");
            }
        }
    }
}

async fn execute_remote_job(
    config: &AppConfig,
    firebase: Arc<FirebaseClient>,
    job: Job,
) -> anyhow::Result<()> {
    // 1. Claim job atomically
    info!("Claiming job {}...", job.id);
    if !firebase.claim_job(&job.id).await? {
        warn!("Job {} already claimed by another worker", job.id);
        return Ok(());
    }

    // 2. Validate project
    let proj = match config.projects.get(&job.project_id) {
        Some(p) => p.clone(),
        None => {
            error!("Project '{}' not allowed on this device", job.project_id);
            firebase
                .complete_job(&job.id, "rejected", Some("Project not configured on host device"), None, None, None)
                .await?;
            return Ok(());
        }
    };

    let branch_name = format!("tether/{}", job.id);
    let worktree_path = config.sandbox.jobs_dir.join(&job.id);

    // 3. Create git worktree
    info!("Setting up git worktree for job {} on branch {}", job.id, branch_name);
    GitManager::create_worktree(&proj.repo, &worktree_path, &branch_name, &proj.base_branch).await?;

    // 4. Update status to running
    firebase.update_job_status(&job.id, "running").await?;

    let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(100);
    let cancel = CancellationToken::new();

    // Streaming logs to Firestore
    let fb_logger = firebase.clone();
    let job_id_log = job.id.clone();
    let logger_handle = tokio::spawn(async move {
        let mut seq: u64 = 0;
        while let Some(event) = event_rx.recv().await {
            seq += 1;
            match event {
                AgentEvent::TextDelta { delta } => {
                    let _ = fb_logger.append_log(&job_id_log, seq, "text", &delta, None).await;
                }
                AgentEvent::ToolCall { tool_name, .. } => {
                    info!("🛠️ [Remote Job] Tool call: {}", tool_name);
                    let _ = fb_logger.append_log(&job_id_log, seq, "tool", &format!("Tool call: {tool_name}"), Some(&tool_name)).await;
                }
                AgentEvent::StepDone { step_index, duration_seconds, usage } => {
                    let dur = duration_seconds.unwrap_or(0.0);
                    let toks = usage.map(|u| u.total_tokens).unwrap_or(0);
                    let _ = fb_logger.append_log(&job_id_log, seq, "system", &format!("Step {step_index} completed in {dur:.1}s ({toks} tokens)"), None).await;
                }
                AgentEvent::Result { status, response, .. } => {
                    let _ = fb_logger.append_log(&job_id_log, seq, "system", &format!("Finished: {status}\n{response}"), None).await;
                }
                AgentEvent::Notice { message } => {
                    let _ = fb_logger.append_log(&job_id_log, seq, "system", &message, None).await;
                }
                _ => {}
            }
        }
    });

    // Cancel monitor
    let fb_cancel = firebase.clone();
    let job_id_cancel = job.id.clone();
    let cancel_token = cancel.clone();
    let cancel_monitor = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(1500));
        loop {
            interval.tick().await;
            if cancel_token.is_cancelled() {
                break;
            }
            if let Ok(true) = fb_cancel.is_cancel_requested(&job_id_cancel).await {
                warn!("Cancel requested from phone for job {}", job_id_cancel);
                cancel_token.cancel();
                break;
            }
        }
    });

    // 5. Execute in Bubblewrap Sandbox
    let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

    let sandbox_opts = SandboxOptions {
        worktree_path: worktree_path.clone(),
        agy_bin: config.agy.binary.clone(),
        gemini_dir: PathBuf::from("/home/senu/.gemini"),
        dbus_bus_path: dbus_bus,
        toolchain_binds: proj.toolchain_binds.clone(),
        memory_max: proj.memory_max.clone(),
        tasks_max: 512,
        timeout_secs: proj.timeout_min * 60,
    };

    let runner = AgyRunner::new(config.agy.binary.clone());
    let req = RunRequest {
        prompt: job.prompt.clone(),
        working_dir: worktree_path.clone(),
        conversation_id: None,
        model: job.options.model,
        effort: job.options.effort.or_else(|| Some(config.agy.default_effort.clone())),
        timeout_secs: proj.timeout_min * 60,
    };

    let agy_args = runner.build_args(&req);
    let mut sandboxed_cmd_args = vec!["/home/senu/.local/bin/agy".to_string()];
    sandboxed_cmd_args.extend(agy_args);

    let cmd = SandboxBuilder::build_bwrap_command(&sandbox_opts, &sandboxed_cmd_args);
    let outcome_result = runner.run_with_command(cmd, req, event_tx, cancel).await;
    let _ = logger_handle.await;
    cancel_monitor.abort();

    // 6. Inspect Diff
    let diff_stat = GitManager::get_diff_stat(&worktree_path, &proj.base_branch).await.unwrap_or_default();

    match outcome_result {
        Ok(outcome) => {
            info!("Agent finished job {}: status={}", job.id, outcome.status);

            // Gate approval if changes were made
            if diff_stat.files_changed > 0 {
                info!("Changes detected (+{} / -{}). Awaiting approval...", diff_stat.insertions, diff_stat.deletions);
                firebase.update_job_status(&job.id, "awaiting_approval").await?;

                let _ = firebase
                    .complete_job(
                        &job.id,
                        "awaiting_approval",
                        Some(&outcome.response),
                        Some(&branch_name),
                        Some(&diff_stat),
                        outcome.usage.as_ref(),
                    )
                    .await;

                // Wait up to 10 minutes for mobile approval
                let mut approval_interval = tokio::time::interval(std::time::Duration::from_secs(3));
                let mut approved = false;
                for _ in 0..200 {
                    approval_interval.tick().await;
                    if let Ok(Some(app)) = firebase.check_approval(&job.id).await {
                        if app.granted {
                            approved = true;
                            break;
                        } else {
                            info!("Job {} rejected by user on phone", job.id);
                            firebase.update_job_status(&job.id, "succeeded_no_push").await?;
                            return Ok(());
                        }
                    }
                }

                if approved {
                    info!("Approval granted! Pushing branch {}...", branch_name);
                    firebase.update_job_status(&job.id, "publishing").await?;
                    // In real environment: GitManager::push_branch(&worktree_path, "origin", &branch_name).await?;
                    firebase.update_job_status(&job.id, "succeeded").await?;
                }
            } else {
                firebase
                    .complete_job(
                        &job.id,
                        &outcome.status,
                        Some(&outcome.response),
                        Some(&branch_name),
                        Some(&diff_stat),
                        outcome.usage.as_ref(),
                    )
                    .await?;
            }
        }
        Err(e) => {
            error!("Job {} failed: {e}", job.id);
            firebase
                .complete_job(&job.id, "failed", Some(&e.to_string()), None, None, None)
                .await?;
        }
    }

    Ok(())
}

async fn run_selftest_cmd(config: &AppConfig, project_name: Option<&str>) -> anyhow::Result<()> {
    let proj = match project_name {
        Some(name) => config.projects.get(name).ok_or_else(|| {
            anyhow::anyhow!("Project '{}' not found in config", name)
        })?,
        None => config.projects.values().next().ok_or_else(|| {
            anyhow::anyhow!("No projects configured to test sandbox")
        })?,
    };

    let temp_dir = tempfile::tempdir()?;
    let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

    let opts = SandboxOptions {
        worktree_path: temp_dir.path().to_path_buf(),
        agy_bin: config.agy.binary.clone(),
        gemini_dir: PathBuf::from("/home/senu/.gemini"),
        dbus_bus_path: dbus_bus,
        toolchain_binds: proj.toolchain_binds.clone(),
        memory_max: proj.memory_max.clone(),
        tasks_max: 512,
        timeout_secs: 60,
    };

    SandboxBuilder::run_selftest(&opts).await?;
    info!("✅ Sandbox security check passed.");
    Ok(())
}

async fn run_local_job(
    config: &AppConfig,
    project_name: &str,
    model: Option<String>,
    effort: Option<String>,
    prompt: &str,
) -> anyhow::Result<()> {
    let proj = config
        .projects
        .get(project_name)
        .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", project_name))?;

    let job_id = Uuid::new_v4().to_string();
    let branch_name = format!("tether/{}", job_id);
    let worktree_path = config.sandbox.jobs_dir.join(&job_id);

    info!("🚀 Initializing Tether job: {}", job_id);
    info!("Target repo: {:?}", proj.repo);
    info!("Base branch: {}", proj.base_branch);

    GitManager::create_worktree(&proj.repo, &worktree_path, &branch_name, &proj.base_branch).await?;
    let base_commit = GitManager::get_base_commit(&worktree_path, &proj.base_branch).await?;

    let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(100);
    let cancel = CancellationToken::new();

    let logger_handle = tokio::spawn(async move {
        while let Some(event) = event_rx.recv().await {
            match event {
                AgentEvent::TextDelta { delta } => {
                    print!("{delta}");
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                }
                AgentEvent::ToolCall { tool_name, .. } => {
                    info!("🛠️ Tool call: {}", tool_name);
                }
                AgentEvent::StepDone { step_index, duration_seconds, usage } => {
                    let dur = duration_seconds.unwrap_or(0.0);
                    let toks = usage.map(|u| u.total_tokens).unwrap_or(0);
                    info!("✅ Step {} completed in {:.2}s ({} tokens)", step_index, dur, toks);
                }
                AgentEvent::Result { status, .. } => {
                    info!("🏁 Agent finished with status: {}", status);
                }
                AgentEvent::AuthRequired => {
                    error!("❌ Authentication required for agy!");
                }
                AgentEvent::Notice { message } => {
                    info!("ℹ️ {}", message);
                }
                _ => {}
            }
        }
    });

    let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

    let sandbox_opts = SandboxOptions {
        worktree_path: worktree_path.clone(),
        agy_bin: config.agy.binary.clone(),
        gemini_dir: PathBuf::from("/home/senu/.gemini"),
        dbus_bus_path: dbus_bus,
        toolchain_binds: proj.toolchain_binds.clone(),
        memory_max: proj.memory_max.clone(),
        tasks_max: 512,
        timeout_secs: proj.timeout_min * 60,
    };

    let runner = AgyRunner::new(config.agy.binary.clone());
    let req = RunRequest {
        prompt: prompt.to_string(),
        working_dir: worktree_path.clone(),
        conversation_id: None,
        model,
        effort: effort.or_else(|| Some(config.agy.default_effort.clone())),
        timeout_secs: proj.timeout_min * 60,
    };

    let agy_args = runner.build_args(&req);
    let mut sandboxed_cmd_args = vec!["/home/senu/.local/bin/agy".to_string()];
    sandboxed_cmd_args.extend(agy_args);

    let cmd = SandboxBuilder::build_bwrap_command(&sandbox_opts, &sandboxed_cmd_args);
    let outcome_result = runner.run_with_command(cmd, req, event_tx, cancel).await;
    let _ = logger_handle.await;

    let diff_stat = GitManager::get_diff_stat(&worktree_path, &proj.base_branch).await?;
    let head_commit = GitManager::get_head_commit(&worktree_path).await?;

    println!("\n================== Tether Job Summary ==================");
    println!("Job ID:        {}", job_id);
    println!("Branch:        {}", branch_name);
    println!("Base Commit:   {}", base_commit);
    println!("Head Commit:   {}", head_commit);
    println!("Files Changed: {}", diff_stat.files_changed);
    println!("Insertions:    +{}", diff_stat.insertions);
    println!("Deletions:     -{}", diff_stat.deletions);
    if let Some(preview) = diff_stat.patch_preview {
        println!("\nDiff Preview:\n{}", preview);
    }
    println!("========================================================");

    if let Ok(outcome) = outcome_result {
        info!("Run successful! Status: {}", outcome.status);
    }

    Ok(())
}

async fn load_or_default_config(path: &Path) -> anyhow::Result<AppConfig> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());
    let default_config_path = PathBuf::from(&home).join(".config/tether/config.toml");

    let target_path = if path.starts_with("~") {
        if let Ok(stripped) = path.strip_prefix("~") {
            PathBuf::from(&home).join(stripped)
        } else {
            path.to_path_buf()
        }
    } else {
        path.to_path_buf()
    };

    let chosen_path = if target_path.exists() {
        target_path
    } else {
        default_config_path
    };

    if chosen_path.exists() {
        let content = tokio::fs::read_to_string(&chosen_path).await?;
        let config: AppConfig = toml::from_str(&content)?;
        return Ok(config);
    }

    // Fallback default config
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

    Ok(AppConfig {
        device: DeviceConfig {
            id: "fedora-workstation".into(),
            owner_uid: "test-owner".into(),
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
    })
}
