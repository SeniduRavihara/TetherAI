use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tether_agy::{AgentEvent, AgyRunner, RunRequest};
use tether_core::config::{
    AppConfig, DeviceConfig, FirebaseConfig, LimitsConfig, PreviewConfig, ProjectConfig,
    SandboxConfig,
};
use tether_git::GitManager;
use tether_sandbox::{SandboxBuilder, SandboxOptions};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, Level};
use tracing_subscriber::FmtSubscriber;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(name = "tetherd", about = "Tether Daemon & CLI")]
struct Cli {
    #[arg(short, long, default_value = "~/.config/tether/config.toml")]
    config: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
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
        Commands::Run {
            project,
            model,
            effort,
            prompt,
        } => {
            run_local_job(&config, &project, model, effort, &prompt).await?;
        }
        Commands::SandboxSelftest { project } => {
            run_selftest_cmd(&config, project.as_deref()).await?;
        }
    }

    Ok(())
}

async fn run_selftest_cmd(config: &AppConfig, project_name: Option<&str>) -> anyhow::Result<()> {
    let proj = match project_name {
        Some(name) => config
            .projects
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", name))?,
        None => config
            .projects
            .values()
            .next()
            .ok_or_else(|| anyhow::anyhow!("No projects configured to test sandbox"))?,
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

    // 1. Create Git Worktree
    GitManager::create_worktree(&proj.repo, &worktree_path, &branch_name, &proj.base_branch)
        .await?;

    let base_commit = GitManager::get_base_commit(&worktree_path, &proj.base_branch).await?;
    info!("Base commit: {}", base_commit);

    // 2. Set up channels for streaming logs
    let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(100);
    let cancel = CancellationToken::new();

    // Spawn logger task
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
                AgentEvent::StepDone {
                    step_index,
                    duration_seconds,
                    usage,
                } => {
                    let dur = duration_seconds.unwrap_or(0.0);
                    let toks = usage.map(|u| u.total_tokens).unwrap_or(0);
                    info!(
                        "✅ Step {} completed in {:.2}s ({} tokens)",
                        step_index, dur, toks
                    );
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

    // 3. Build sandboxed command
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

    // 4. Inspect Diff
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

    match outcome_result {
        Ok(outcome) => {
            info!("Run successful! Status: {}", outcome.status);
            if let Some(usage) = outcome.usage {
                info!("Total tokens used: {}", usage.total_tokens);
            }
        }
        Err(e) => {
            error!("Run failed with error: {e}");
        }
    }

    Ok(())
}

async fn load_or_default_config(path: &Path) -> anyhow::Result<AppConfig> {
    let expanded = if let Ok(stripped) = path.strip_prefix("~") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());
        PathBuf::from(home).join(stripped)
    } else {
        path.to_path_buf()
    };

    if expanded.exists() {
        let content = tokio::fs::read_to_string(&expanded).await?;
        let config: AppConfig = toml::from_str(&content)?;
        return Ok(config);
    }

    // Default configuration
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());
    let mut projects = HashMap::new();

    // Default test project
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
    })
}
