use anyhow::{bail, ensure, Context, Result};
use async_trait::async_trait;
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tether_core::config::AppConfig;
use tether_core::db::Database;
use tether_core::job::{Job, JobOptions, JobStatus, LogEvent, LogKind};
use tether_engine::{Engine, JobSink};
use tether_ipc::{socket_path, Client, Event, Handler, Project, Reply, Request, Server, Snapshot};
use tether_sandbox::{SandboxBuilder, SandboxOptions};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::broadcast;
use tracing::{info, warn};

mod remote;

#[derive(Parser)]
#[command(
    name = "tetherd",
    version,
    about = "Runs coding tasks from your phone in a sandbox"
)]
struct Cli {
    /// Defaults to ~/.config/tether/config.toml
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the background service (default)
    Daemon,
    /// Send a task to the running daemon and follow it
    Run {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short, long)]
        effort: Option<String>,
        /// Continue the last conversation in this project
        #[arg(long = "continue")]
        resume: bool,
        prompt: String,
    },
    /// Show the connection and recent jobs
    Status,
    /// Push a finished job's branch
    Approve { id: String },
    /// Keep a finished job's branch on this computer
    Decline { id: String },
    /// Stop a job
    Cancel { id: String },
    /// Allow one signed-in phone user to control this computer
    Pair { uid: String },
    /// Check the sandbox boundaries
    SandboxSelftest,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .init();
    let cli = Cli::parse();
    let path = cli.config.unwrap_or_else(AppConfig::default_path);
    match cli.command.unwrap_or(Commands::Daemon) {
        Commands::Daemon => daemon(AppConfig::load(&path)?).await,
        Commands::Pair { uid } => pair(&path, &uid),
        Commands::SandboxSelftest => {
            selftest().await?;
            println!("Every sandbox boundary holds.");
            Ok(())
        }
        Commands::Status => status().await,
        Commands::Approve { id } => simple(|id| Request::Decide { id, granted: true }, &id).await,
        Commands::Decline { id } => simple(|id| Request::Decide { id, granted: false }, &id).await,
        Commands::Cancel { id } => simple(|id| Request::Cancel { id }, &id).await,
        Commands::Run {
            project,
            model,
            effort,
            resume,
            prompt,
        } => {
            let options = JobOptions {
                model,
                effort,
                ..Default::default()
            };
            follow(project, prompt, options, resume).await
        }
    }
}

// ---- daemon

struct Broadcast(broadcast::Sender<Event>);

#[async_trait]
impl JobSink for Broadcast {
    async fn job_changed(&self, job: &Job) {
        let _ = self.0.send(Event::Job(Box::new(job.clone())));
    }

    async fn log(&self, job: &Job, event: &LogEvent) {
        let _ = self.0.send(Event::Log {
            job_id: job.id.clone(),
            event: event.clone(),
        });
    }
}

struct Local {
    engine: Engine,
    state: remote::State,
    agent_version: String,
}

#[async_trait]
impl Handler for Local {
    async fn handle(&self, request: Request) -> Result<Reply, String> {
        let engine = &self.engine;
        let db = engine.db();
        let text = |e: &dyn std::fmt::Display| e.to_string();
        match request {
            Request::Snapshot => {
                let config = engine.config();
                Ok(Reply::Snapshot(Box::new(Snapshot {
                    device: config.device.id.clone(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    agent_version: self.agent_version.clone(),
                    remote: self.state.get(),
                    projects: config
                        .project_names()
                        .into_iter()
                        .map(|name| Project {
                            repo: config.projects[&name].repo.clone(),
                            base_branch: config.projects[&name].base_branch.clone(),
                            name,
                        })
                        .collect(),
                    jobs: db.list_jobs(300).map_err(|e| text(&e))?,
                    chats: db.list_chats(None, 100).map_err(|e| text(&e))?,
                })))
            }
            Request::Submit {
                project,
                prompt,
                options,
            } => {
                let mut job = Job::new(&project, prompt.trim(), options);
                let config = &engine.config().device;
                job.device_id = config.id.clone();
                job.owner_uid = config.owner_uid.clone();
                let id = job.id.clone();
                engine.submit(job).await.map_err(|e| text(&e))?;
                Ok(Reply::Submitted(id))
            }
            Request::Cancel { id } if engine.cancel(&id) => Ok(Reply::Done),
            Request::Cancel { .. } => Err("This job is not running".into()),
            Request::Decide { id, granted } => engine
                .decide(&id, granted)
                .map(|_| Reply::Done)
                .map_err(|e| text(&e)),
            Request::StopPreview { id } => engine
                .stop_preview(&id)
                .await
                .map(|_| Reply::Done)
                .map_err(|e| text(&e)),
            Request::Logs { id } => db.get_logs(&id).map(Reply::Logs).map_err(|e| text(&e)),
            Request::Screenshots { id } => db
                .get_screenshots(&id)
                .map(Reply::Screenshots)
                .map_err(|e| text(&e)),
            Request::Selftest => selftest().await.map(|_| Reply::Done).map_err(|e| text(&e)),
        }
    }
}

async fn daemon(config: AppConfig) -> Result<()> {
    let server = Server::bind(&socket_path()).await?;
    let (events, _) = broadcast::channel(2048);
    let state = remote::State::new(events.clone());
    let agent_version = agent_version(&config).await;
    let mut sinks: Vec<Arc<dyn JobSink>> = vec![Arc::new(Broadcast(events.clone()))];
    let client = match remote::connect(&config) {
        Ok(client) => {
            sinks.push(Arc::new(remote::FirebaseSink::new(client.clone())));
            Some(client)
        }
        Err(reason) => {
            state.set(tether_ipc::RemoteState::Off(reason));
            None
        }
    };
    let db = tokio::task::spawn_blocking(Database::open_default).await??;
    let engine = Engine::new(config.clone(), db, sinks);
    engine.recover().await?;
    info!(
        "Tether {} is ready on {}",
        env!("CARGO_PKG_VERSION"),
        config.device.id
    );

    let cleaner = engine.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = cleaner.clean_up().await {
                warn!("Clean-up failed: {e}");
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
    if let Some(client) = client.clone() {
        let version = agent_version.clone();
        tokio::spawn(remote::run(engine.clone(), client, state.clone(), version));
    }
    let local = Arc::new(Local {
        engine,
        state,
        agent_version: agent_version.clone(),
    });
    let mut stop = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = server.serve(local, events) => {}
        _ = stop.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    info!("Stopping");
    if let Some(client) = client {
        let last = remote::heartbeat(&client, &config, "offline", &agent_version);
        let _ = tokio::time::timeout(Duration::from_secs(4), last).await;
    }
    Ok(())
}

async fn agent_version(config: &AppConfig) -> String {
    let run = tokio::process::Command::new(&config.agy.binary)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(out)) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        _ => {
            warn!("{} did not report a version", config.agy.binary.display());
            "unavailable".into()
        }
    }
}

async fn selftest() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join(".git"), "gitdir: /nowhere")?;
    let options = SandboxOptions {
        worktree_path: dir.path().into(),
        git_dir: None,
        agent: None,
        toolchain_binds: vec![],
        npm_cache: None,
        memory_max: "256M".into(),
        tasks_max: 64,
    };
    Ok(SandboxBuilder::run_selftest(&options).await?)
}

fn pair(path: &Path, uid: &str) -> Result<()> {
    ensure!(
        (20..=128).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_alphanumeric()),
        "That is not a Firebase user id. Copy the whole command from your phone."
    );
    let text =
        std::fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    let mut config: toml_edit::DocumentMut = text.parse()?;
    config["device"]["owner_uid"] = toml_edit::value(uid);
    let temp = path.with_extension("toml.new");
    std::fs::write(&temp, config.to_string())?;
    std::fs::rename(&temp, path)?;
    println!("Paired. Restart the daemon to apply it: systemctl --user restart tetherd");
    Ok(())
}

// ---- command line

async fn open() -> Result<(Client, tokio::sync::mpsc::UnboundedReceiver<Event>)> {
    Client::connect(&socket_path())
        .await
        .context("The Tether daemon is not running. Start it with: systemctl --user start tetherd")
}

async fn snapshot(client: &Client) -> Result<Snapshot> {
    match client.request(Request::Snapshot).await {
        Ok(Reply::Snapshot(snapshot)) => Ok(*snapshot),
        Ok(_) => bail!("Unexpected answer from the daemon"),
        Err(e) => bail!(e),
    }
}

/// Accepts the short id that `status` prints.
async fn simple(request: impl Fn(String) -> Request, id: &str) -> Result<()> {
    let (client, _events) = open().await?;
    let jobs = snapshot(&client).await?.jobs;
    let matches: Vec<_> = jobs.iter().filter(|j| j.id.starts_with(id)).collect();
    let [job] = matches[..] else {
        bail!("{} jobs match '{id}'", matches.len());
    };
    client
        .request(request(job.id.clone()))
        .await
        .map_err(anyhow::Error::msg)?;
    println!("Done.");
    Ok(())
}

async fn status() -> Result<()> {
    let (client, _events) = open().await?;
    let snapshot = snapshot(&client).await?;
    println!(
        "Computer  {} (Tether {})",
        snapshot.device, snapshot.version
    );
    println!("Agent     agy {}", snapshot.agent_version);
    println!("Phone     {:?}", snapshot.remote);
    for job in snapshot.jobs.iter().take(10) {
        let prompt =
            tether_core::session::truncate_chars(job.prompt.lines().next().unwrap_or(""), 60);
        let id: String = job.id.chars().take(8).collect();
        println!(
            "{id}  {:<18} {:<20} {prompt}",
            job.status.name(),
            job.project_id
        );
    }
    Ok(())
}

async fn follow(
    project: String,
    prompt: String,
    mut options: JobOptions,
    resume: bool,
) -> Result<()> {
    let (client, mut events) = open().await?;
    if resume {
        let jobs = snapshot(&client).await?.jobs;
        let last = jobs
            .iter()
            .find(|j| j.project_id == project && j.resumable)
            .context("There is no conversation to continue in this project")?;
        options.thread_id = Some(last.thread_id().into());
        options.parent_job_id = Some(last.id.clone());
        options.turn = last.options.turn + 1;
    }
    let request = Request::Submit {
        project,
        prompt,
        options,
    };
    let id = match client.request(request).await {
        Ok(Reply::Submitted(id)) => id,
        Ok(_) => bail!("Unexpected answer from the daemon"),
        Err(e) => bail!(e),
    };
    while let Some(event) = events.recv().await {
        match event {
            Event::Log { job_id, event } if job_id == id => match event.kind {
                LogKind::Text => print!("{}", event.text),
                _ => println!("\n[{}]", event.text),
            },
            Event::Job(job) if job.id == id => {
                if let Some(error) = &job.error {
                    bail!("{}", error.message);
                }
                let waiting = job.status == JobStatus::AwaitingApproval;
                if !waiting && !job.status.is_terminal() {
                    continue;
                }
                println!("\n\n{}", job.summary.as_deref().unwrap_or_default());
                if let Some(patch) = job
                    .diff_stat
                    .as_ref()
                    .and_then(|d| d.patch_preview.as_ref())
                {
                    println!(
                        "\n{patch}\nBranch {}",
                        job.branch.as_deref().unwrap_or_default()
                    );
                }
                if let Some(url) = job.preview_url.as_ref().or(job.local_preview_url.as_ref()) {
                    println!("Preview {url}");
                }
                if waiting {
                    println!("Push it with: tetherd approve {}", &id[..8]);
                }
                return Ok(());
            }
            _ => {}
        }
    }
    bail!("The daemon stopped")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_changes_only_the_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "# mine\n[device]\nid = \"laptop\" # keep\nowner_uid = \"\"\n",
        )
        .unwrap();
        assert!(pair(&path, "short").is_err());
        assert!(pair(&path, "abc\"def-ghijklmnopqrstuv").is_err());
        pair(&path, "AbCdEfGhIjKlMnOpQrStUvWx1234").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine\n[device]\nid = \"laptop\" # keep\nowner_uid = \"AbCdEfGhIjKlMnOpQrStUvWx1234\"\n"
        );
    }
}
