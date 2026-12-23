//! Runs jobs from any source: phone, desktop or command line.
use async_trait::async_trait;
use chrono::{Duration as Age, Utc};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tether_agy::{AgentEvent, AgyRunner, RunOutcome, RunRequest};
use tether_core::config::{home, AppConfig, ProjectConfig};
use tether_core::db::Database;
use tether_core::error::{Result, TetherError};
use tether_core::job::{ApprovalState, Job, JobError, JobStatus, LogEvent, LogKind, Screenshot};
use tether_core::session::{is_new_chat_instruction, short_id, AgChatDetails};
use tether_core::system_prompt::with_context;
use tether_git::GitManager;
use tether_preview::Preview;
use tether_sandbox::{AgentAccess, DbusProxy, SandboxBuilder, SandboxOptions};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

/// The agent ends its answer with this when the user asked to see the app and no file changed.
const SHOW_PREVIEW: &str = "[ACTION:PREVIEW]";

/// Receives every change, for example to show it on a phone or in the desktop app.
#[async_trait]
pub trait JobSink: Send + Sync {
    async fn job_changed(&self, job: &Job);
    async fn log(&self, job: &Job, event: &LogEvent);
    async fn screenshot(&self, _job: &Job, _shot: &Screenshot) {}
}

struct Control {
    cancel: CancellationToken,
    decision: watch::Sender<Option<bool>>,
}

struct Inner {
    config: AppConfig,
    db: Database,
    sinks: Vec<Arc<dyn JobSink>>,
    permits: Semaphore,
    active: Mutex<HashMap<String, Control>>,
    previews: Mutex<HashMap<String, Preview>>,
    /// Serializes read-change-write of a job and keeps sinks in the same order.
    writes: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

impl Engine {
    pub fn new(config: AppConfig, db: Database, sinks: Vec<Arc<dyn JobSink>>) -> Self {
        Self(Arc::new(Inner {
            permits: Semaphore::new(config.limits.max_concurrent_jobs.max(1)),
            config,
            db,
            sinks,
            active: Mutex::default(),
            previews: Mutex::default(),
            writes: tokio::sync::Mutex::default(),
        }))
    }

    pub fn config(&self) -> &AppConfig {
        &self.0.config
    }

    pub fn db(&self) -> &Database {
        &self.0.db
    }

    /// Accepts a job and runs it in the background.
    pub async fn submit(&self, mut job: Job) -> Result<()> {
        if job.prompt.trim().is_empty() || job.prompt.chars().count() > 4000 {
            return Err(TetherError::Validation(
                "A prompt needs 1 to 4000 characters".into(),
            ));
        }
        if job.id.is_empty()
            || job.id.len() > 128
            || !job
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(TetherError::Validation("Invalid job id".into()));
        }
        if self.0.db.get_job(&job.id).map_err(db_error)?.is_some() {
            return Err(TetherError::Validation("This job already exists".into()));
        }
        job.status = JobStatus::Queued;
        let refusal = self.refusal(&job)?;
        self.save(&job).await?;
        if let Some(reason) = refusal {
            self.finish(&job.id, JobStatus::Rejected, Some(("rejected", reason)))
                .await?;
            return Ok(());
        }
        let control = self.register(&job.id);
        self.spawn(job, control);
        Ok(())
    }

    fn register(&self, id: &str) -> (CancellationToken, watch::Receiver<Option<bool>>) {
        let cancel = CancellationToken::new();
        let (decision, receiver) = watch::channel(None);
        self.0.active.lock().unwrap().insert(
            id.into(),
            Control {
                cancel: cancel.clone(),
                decision,
            },
        );
        (cancel, receiver)
    }

    fn spawn(&self, job: Job, control: (CancellationToken, watch::Receiver<Option<bool>>)) {
        let engine = self.clone();
        tokio::spawn(async move {
            let id = job.id.clone();
            let (cancel, decision) = control;
            let result = match job.status {
                JobStatus::AwaitingApproval => engine.await_approval(&id, decision, &cancel).await,
                _ => engine.run(job, decision, &cancel).await,
            };
            if let Err(e) = result {
                error!("Job {id} failed: {e}");
                let (status, code) = match e {
                    TetherError::Canceled => (JobStatus::Canceled, "canceled"),
                    TetherError::Timeout(_) => (JobStatus::TimedOut, "timed_out"),
                    TetherError::AuthRequired => (JobStatus::Failed, "auth_required"),
                    _ => (JobStatus::Failed, "failed"),
                };
                if let Err(e) = engine
                    .finish(&id, status, Some((code, e.to_string())))
                    .await
                {
                    error!("Could not record the result of {id}: {e}");
                }
            }
            engine.0.active.lock().unwrap().remove(&id);
        });
    }

    /// Why this job may not run, if anything forbids it.
    fn refusal(&self, job: &Job) -> Result<Option<String>> {
        if self.0.config.get_project(&job.project_id).is_none() {
            return Ok(Some(format!(
                "Project '{}' is not configured on this computer",
                job.project_id
            )));
        }
        let limits = &self.0.config.limits;
        let day = self
            .0
            .db
            .jobs_since(Utc::now() - Age::hours(24))
            .map_err(db_error)?;
        let hour_ago = Utc::now() - Age::hours(1);
        let recent = day
            .iter()
            .filter(|j| j.created_at > hour_ago && j.status != JobStatus::Rejected)
            .count();
        if recent >= limits.max_jobs_per_hour {
            return Ok(Some(format!(
                "The limit of {} jobs per hour is reached",
                limits.max_jobs_per_hour
            )));
        }
        let tokens: u64 = day
            .iter()
            .filter_map(|j| j.usage.as_ref())
            .map(|u| u.total_tokens)
            .sum();
        if tokens >= limits.daily_token_budget {
            return Ok(Some(format!(
                "The daily budget of {} tokens is used up",
                limits.daily_token_budget
            )));
        }
        Ok(None)
    }

    pub fn cancel(&self, id: &str) -> bool {
        let active = self.0.active.lock().unwrap();
        active.get(id).inspect(|c| c.cancel.cancel()).is_some()
    }

    /// Approves or declines the push of a job that is waiting for it.
    pub fn decide(&self, id: &str, granted: bool) -> Result<()> {
        let waiting = self
            .0
            .db
            .get_job(id)
            .map_err(db_error)?
            .is_some_and(|j| j.status == JobStatus::AwaitingApproval);
        let active = self.0.active.lock().unwrap();
        match active.get(id).filter(|_| waiting) {
            Some(control) => {
                let _ = control.decision.send(Some(granted));
                Ok(())
            }
            None => Err(TetherError::Validation(
                "This job is not waiting for approval".into(),
            )),
        }
    }

    /// Picks up jobs that a previous daemon left unfinished.
    pub async fn recover(&self) -> Result<()> {
        for job in self.0.db.list_jobs(500).map_err(db_error)? {
            if job.preview_url.is_some() || job.local_preview_url.is_some() {
                self.clear_preview(&job.id).await?;
            }
            match job.status {
                status if status.is_terminal() => {}
                JobStatus::Queued | JobStatus::AwaitingApproval => {
                    let control = self.register(&job.id);
                    self.spawn(job, control);
                }
                _ => {
                    let reason = "The daemon stopped while this job was running".to_string();
                    self.finish(&job.id, JobStatus::Failed, Some(("interrupted", reason)))
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Removes checkouts of old finished jobs. Their commits stay on the job branch.
    pub async fn clean_up(&self) -> Result<()> {
        let age = Age::hours(self.0.config.sandbox.retention_hours.max(1) as i64);
        for job in self.0.db.list_jobs(1000).map_err(db_error)? {
            let old = job.finished_at.is_some_and(|t| t < Utc::now() - age);
            let worktree = self.0.config.sandbox.jobs_dir.join(&job.id);
            if !job.status.is_terminal() || !old || !worktree.exists() {
                continue;
            }
            let busy = self.0.previews.lock().unwrap().contains_key(&job.id);
            let Some(project) = self.0.config.get_project(&job.project_id) else {
                continue;
            };
            if busy {
                continue;
            }
            // Everything is committed at the end of a run, so a difference means someone edited it.
            match GitManager::get_diff_stat(&worktree, "HEAD").await {
                Ok(diff) if diff.files_changed == 0 => {
                    if let Err(e) = GitManager::remove_worktree(&project.repo, &worktree).await {
                        warn!("Could not remove {worktree:?}: {e}");
                    }
                }
                Ok(_) => info!("Keeping {worktree:?}: it has uncommitted changes"),
                Err(e) => warn!("Could not inspect {worktree:?}: {e}"),
            }
        }
        Ok(())
    }

    // ---- running a job

    async fn run(
        &self,
        job: Job,
        decision: watch::Receiver<Option<bool>>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let permit = tokio::select! {
            permit = self.0.permits.acquire() => permit.map_err(|_| TetherError::Canceled)?,
            _ = cancel.cancelled() => return Err(TetherError::Canceled),
        };
        let project = self
            .0
            .config
            .get_project(&job.project_id)
            .cloned()
            .ok_or_else(|| TetherError::Config("Project not configured".into()))?;
        let job = self
            .update(&job.id, |j| {
                j.status = JobStatus::Preparing;
                j.started_at = Some(Utc::now());
            })
            .await?;

        let parent = self.parent(&job)?;
        let start = parent
            .as_ref()
            .and_then(|p| p.head_commit.clone())
            .or_else(|| job.options.base.clone())
            .unwrap_or_else(|| project.base_branch.clone());
        let start = GitManager::get_base_commit(&project.repo, &start).await?;
        let branch = format!("tether/{}", job.id);
        let worktree = self.0.config.sandbox.jobs_dir.join(&job.id);
        GitManager::create_worktree(&project.repo, &worktree, &branch, &start).await?;
        let job = self
            .update(&job.id, |j| {
                j.status = JobStatus::Running;
                j.branch = Some(branch.clone());
                j.base_branch = Some(project.base_branch.clone());
                j.base_commit = Some(start.clone());
            })
            .await?;

        let mut sandbox = SandboxOptions {
            worktree_path: worktree.clone(),
            git_dir: Some(GitManager::git_dir(&project.repo).await?),
            agent: None,
            toolchain_binds: project.toolchain_binds.clone(),
            npm_cache: None,
            memory_max: project.memory_max.clone(),
            tasks_max: 1024,
        };
        let conversation = match is_new_chat_instruction(&job.prompt) {
            true => None,
            false => parent
                .and_then(|p| p.agy_conversation_id)
                .or_else(|| job.options.conversation_id.clone()),
        };
        let outcome = self
            .run_agent(&job, &project, &sandbox, conversation, cancel)
            .await;
        sandbox.agent = None;

        // Commit even after a failure, so that partial work is never lost.
        let diff = GitManager::get_diff_stat(&worktree, &start).await?;
        let subject: String = job
            .prompt
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(72)
            .collect();
        GitManager::commit_changes(&worktree, &format!("{subject}\n\nTether job {}", job.id))
            .await?;
        let head = GitManager::get_head_commit(&worktree).await?;
        let changed = diff.files_changed > 0;
        self.update(&job.id, |j| {
            j.head_commit = Some(head);
            j.diff_stat = Some(diff);
        })
        .await?;
        let outcome = outcome?;
        let succeeded = matches!(
            outcome.status.to_ascii_lowercase().as_str(),
            "success" | "succeeded" | "completed" | "ok"
        );
        let job = self
            .update(&job.id, |j| {
                j.summary = Some(
                    outcome
                        .response
                        .replace("[ACTION:NEW_CHAT]", "")
                        .replace(SHOW_PREVIEW, "")
                        .trim()
                        .into(),
                );
                j.usage = outcome.usage.clone();
                j.resumable = succeeded;
                j.agy_conversation_id = match outcome.action_command.as_deref() {
                    Some("NEW_CHAT") => None,
                    _ => outcome.conversation_id.clone().filter(|c| !c.is_empty()),
                };
            })
            .await?;
        self.record_chat(&job, &outcome);
        if !succeeded {
            return Err(TetherError::Agent(
                "The agent could not finish this task".into(),
            ));
        }
        let asked = outcome.response.contains(SHOW_PREVIEW);
        if !changed && !asked {
            return self.finish(&job.id, JobStatus::Succeeded, None).await;
        }

        self.set_status(&job.id, JobStatus::Verifying).await?;
        let preview = tokio::select! {
            result = self.preview(&job, &project, &sandbox) => result,
            _ = cancel.cancelled() => return Err(TetherError::Canceled),
        };
        if let Err(reason) = preview {
            self.note(&job, format!("No preview. {reason}")).await;
            // Someone who asked for the link should not have to look in the log.
            if asked {
                self.update(&job.id, |j| {
                    let answer = j.summary.take().unwrap_or_default();
                    j.summary = Some(format!(
                        "{answer}\n\n**The preview did not start.** {reason}"
                    ));
                })
                .await?;
            }
        }
        if !changed {
            return self.finish(&job.id, JobStatus::Succeeded, None).await;
        }
        // Waiting for a person must not hold up the next job.
        drop(permit);
        if !GitManager::has_remote(&project.repo, "origin").await {
            self.note(
                &job,
                "Saved on the job branch. This project has no 'origin' to push to.",
            )
            .await;
            return self.finish(&job.id, JobStatus::SucceededNoPush, None).await;
        }
        self.update(&job.id, |j| {
            j.status = JobStatus::AwaitingApproval;
            j.finished_at = Some(Utc::now());
        })
        .await?;
        self.await_approval(&job.id, decision, cancel).await
    }

    /// The turn this one continues. It must belong to the same conversation and owner.
    fn parent(&self, job: &Job) -> Result<Option<Job>> {
        let Some(id) = &job.options.parent_job_id else {
            return Ok(None);
        };
        let Some(parent) = self.0.db.get_job(id).map_err(db_error)? else {
            return Err(TetherError::Validation(
                "The previous turn is not on this computer. Start a new conversation.".into(),
            ));
        };
        if parent.project_id != job.project_id
            || parent.owner_uid != job.owner_uid
            || parent.thread_id() != job.thread_id()
        {
            return Err(TetherError::Validation(
                "The previous turn belongs to another conversation".into(),
            ));
        }
        Ok(Some(parent))
    }

    async fn run_agent(
        &self,
        job: &Job,
        project: &ProjectConfig,
        sandbox: &SandboxOptions,
        conversation: Option<String>,
        cancel: &CancellationToken,
    ) -> Result<RunOutcome> {
        let agy = &self.0.config.agy;
        let proxy = DbusProxy::start().await?;
        let mut sandbox = sandbox.clone();
        sandbox.agent = Some(AgentAccess {
            agy_bin: agy.binary.clone(),
            gemini_dir: home().join(".gemini"),
            dbus_socket: proxy.as_ref().map(DbusProxy::socket),
        });
        let prompt = match conversation {
            Some(_) => job.prompt.clone(),
            None => with_context(&job.prompt, &job.project_id, project),
        };
        let pick = |own: &Option<String>, default: &str| {
            own.clone()
                .or_else(|| Some(default.to_string()))
                .filter(|v| !v.is_empty())
        };
        let request = RunRequest {
            prompt,
            working_dir: sandbox.worktree_path.clone(),
            conversation_id: conversation,
            model: pick(&job.options.model, &agy.default_model),
            effort: pick(&job.options.effort, &agy.default_effort),
            timeout_secs: project.timeout_min * 60,
            max_tokens: Some(self.0.config.limits.max_tokens_per_job),
        };
        let runner = AgyRunner::new(agy.binary.clone());
        let mut command = vec!["agy".to_string()];
        command.extend(runner.build_args(&request));
        let command = SandboxBuilder::build_command(&sandbox, &command);

        let (tx, rx) = mpsc::channel(256);
        let (outcome, ()) = tokio::join!(
            runner.run_with_command(command, request, tx, cancel.clone()),
            self.stream_logs(job, rx)
        );
        outcome
    }

    /// Stores agent events. Text is grouped, because each entry is one Firestore write.
    async fn stream_logs(&self, job: &Job, mut rx: mpsc::Receiver<AgentEvent>) {
        let mut text = String::new();
        let mut flush = tokio::time::interval(Duration::from_millis(700));
        loop {
            let event = tokio::select! {
                event = rx.recv() => event,
                _ = flush.tick() => {
                    self.flush_text(job, &mut text).await;
                    continue;
                }
            };
            let Some(event) = event else { break };
            let (kind, line, tool) = match event {
                AgentEvent::TextDelta { delta } => {
                    text.push_str(&delta);
                    continue;
                }
                AgentEvent::ToolCall {
                    tool_name,
                    parameters,
                } => {
                    let detail = parameters.as_ref().and_then(tool_detail);
                    let line = match detail {
                        Some(detail) => format!("{tool_name}: {detail}"),
                        None => tool_name.clone(),
                    };
                    (LogKind::Tool, line, Some(tool_name))
                }
                AgentEvent::Notice { message } => (LogKind::System, message, None),
                AgentEvent::AuthRequired => (
                    LogKind::Error,
                    "Antigravity is signed out. Run `agy login` on the computer.".into(),
                    None,
                ),
                _ => continue,
            };
            self.flush_text(job, &mut text).await;
            self.log(job, kind, line, tool).await;
        }
        self.flush_text(job, &mut text).await;
    }

    async fn flush_text(&self, job: &Job, text: &mut String) {
        if !text.is_empty() {
            self.log(job, LogKind::Text, std::mem::take(text), None)
                .await;
        }
    }

    async fn note(&self, job: &Job, text: impl Into<String>) {
        self.log(job, LogKind::System, text.into(), None).await;
    }

    async fn log(&self, job: &Job, kind: LogKind, text: String, tool_name: Option<String>) {
        let _order = self.0.writes.lock().await;
        let seq = self.0.db.next_log_seq(&job.id).unwrap_or(1);
        let event = LogEvent {
            seq,
            ts: Utc::now(),
            kind,
            text,
            tool_name,
        };
        if let Err(e) = self.0.db.append_log(&job.id, &event) {
            warn!("Could not store a log line: {e}");
        }
        for sink in &self.0.sinks {
            sink.log(job, &event).await;
        }
    }

    // ---- preview

    /// The error says why there is no preview. It never fails the job.
    async fn preview(
        &self,
        job: &Job,
        project: &ProjectConfig,
        sandbox: &SandboxOptions,
    ) -> std::result::Result<(), String> {
        let config = &self.0.config.preview;
        let Some(dev_cmd) = project.dev_cmd.as_deref() else {
            return Err("This project has no dev_cmd in config.toml.".into());
        };
        if !config.enabled || !job.options.start_preview {
            return Err("Previews are switched off.".into());
        }
        if let Some(command) = tether_preview::install_command(project, &sandbox.worktree_path) {
            self.note(job, format!("Installing dependencies: {command}"))
                .await;
            tether_preview::install(sandbox, &command)
                .await
                .map_err(|e| e.to_string())?;
        }
        let preview = tether_preview::start(config, sandbox, dev_cmd)
            .await
            .map_err(|e| e.to_string())?;
        let mut count = 0;
        if config.screenshots && job.options.take_screenshot {
            let shots = tether_preview::screenshots(
                &config.chromium_bin,
                preview.port,
                &project.screenshot_paths,
            )
            .await;
            for shot in &shots {
                if let Err(e) = self.0.db.save_screenshot(&job.id, shot) {
                    warn!("Could not store a screenshot: {e}");
                    continue;
                }
                for sink in &self.0.sinks {
                    sink.screenshot(job, shot).await;
                }
                count += 1;
            }
        }
        let (local, public) = (preview.local_url.clone(), preview.public_url.clone());
        self.0
            .previews
            .lock()
            .unwrap()
            .insert(job.id.clone(), preview);
        let _ = self
            .update(&job.id, |j| {
                j.local_preview_url = Some(local);
                j.preview_url = public;
                j.screenshot_count = count;
            })
            .await;
        let engine = self.clone();
        let id = job.id.clone();
        let ttl = Duration::from_secs(config.ttl_min.max(1) * 60);
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let _ = engine.stop_preview(&id).await;
        });
        Ok(())
    }

    pub async fn stop_preview(&self, id: &str) -> Result<()> {
        let preview = self.0.previews.lock().unwrap().remove(id);
        drop(preview);
        self.clear_preview(id).await
    }

    async fn clear_preview(&self, id: &str) -> Result<()> {
        self.update(id, |j| {
            j.preview_url = None;
            j.local_preview_url = None;
        })
        .await
        .map(drop)
    }

    // ---- approval

    async fn await_approval(
        &self,
        id: &str,
        mut decision: watch::Receiver<Option<bool>>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let job = self.job(id)?;
        let hours = self.0.config.limits.approval_expiry_hours.max(1) as i64;
        let expires = job.finished_at.unwrap_or_else(Utc::now) + Age::hours(hours);
        let left = (expires - Utc::now()).to_std().unwrap_or_default();
        let answer = tokio::select! {
            answer = decision.wait_for(Option::is_some) => answer.ok().and_then(|a| *a),
            _ = tokio::time::sleep(left) => None,
            _ = cancel.cancelled() => Some(false),
        };
        if answer != Some(true) {
            if answer.is_none() {
                self.note(
                    &job,
                    "Approval expired. The changes stay on the job branch.",
                )
                .await;
            }
            return self.finish(id, JobStatus::SucceededNoPush, None).await;
        }
        let project = self
            .0
            .config
            .get_project(&job.project_id)
            .ok_or_else(|| TetherError::Config("Project not configured".into()))?;
        let branch = job
            .branch
            .clone()
            .ok_or_else(|| TetherError::Git("This job has no branch".into()))?;
        self.update(id, |j| {
            j.status = JobStatus::Publishing;
            j.approval = Some(ApprovalState {
                requested: "push".into(),
                granted: true,
                decided_at: Some(Utc::now()),
            });
        })
        .await?;
        GitManager::push_branch(&project.repo, "origin", &branch).await?;
        self.finish(id, JobStatus::Succeeded, None).await
    }

    // ---- stored state

    fn job(&self, id: &str) -> Result<Job> {
        self.0
            .db
            .get_job(id)
            .map_err(db_error)?
            .ok_or_else(|| TetherError::Validation(format!("Unknown job {id}")))
    }

    async fn save(&self, job: &Job) -> Result<()> {
        let _order = self.0.writes.lock().await;
        self.0.db.save_job(job).map_err(db_error)?;
        self.publish(job).await;
        Ok(())
    }

    async fn update(&self, id: &str, change: impl FnOnce(&mut Job)) -> Result<Job> {
        let _order = self.0.writes.lock().await;
        let mut job = self.job(id)?;
        change(&mut job);
        self.0.db.save_job(&job).map_err(db_error)?;
        self.publish(&job).await;
        Ok(job)
    }

    async fn publish(&self, job: &Job) {
        for sink in &self.0.sinks {
            sink.job_changed(job).await;
        }
    }

    async fn set_status(&self, id: &str, status: JobStatus) -> Result<()> {
        self.update(id, |j| j.status = status).await.map(drop)
    }

    async fn finish(
        &self,
        id: &str,
        status: JobStatus,
        error: Option<(&str, String)>,
    ) -> Result<()> {
        self.update(id, |j| {
            j.status = status;
            j.finished_at = Some(Utc::now());
            j.error = error.map(|(code, message)| JobError {
                code: code.into(),
                message,
            });
        })
        .await
        .map(drop)
    }

    fn record_chat(&self, job: &Job, outcome: &RunOutcome) {
        let Some(id) = outcome.conversation_id.clone().filter(|c| !c.is_empty()) else {
            return;
        };
        let chat = AgChatDetails {
            short_id: short_id(&id),
            id: id.clone(),
            project: job.project_id.clone(),
            branch: job.branch.clone().unwrap_or_default(),
            model: job.options.model.clone().unwrap_or_default(),
            prompt: job.prompt.clone(),
            snippet: String::new(),
            status: outcome.status.clone(),
            turns: 1,
            tokens: outcome.usage.as_ref().map_or(0, |u| u.total_tokens),
            created_at: job.created_at.to_rfc3339(),
        };
        let saved = self
            .0
            .db
            .record_run(&chat)
            .and_then(|_| self.0.db.add_message(&id, "user", &job.prompt, 0))
            .and_then(|_| {
                self.0
                    .db
                    .add_message(&id, "agent", &outcome.response, chat.tokens as i64)
            });
        if let Err(e) = saved {
            warn!("Could not store the conversation: {e}");
        }
    }
}

fn db_error(e: impl std::fmt::Display) -> TetherError {
    TetherError::Storage(e.to_string())
}

/// The one parameter worth showing beside a tool's name.
fn tool_detail(parameters: &tether_agy::JsonValue) -> Option<String> {
    [
        "command",
        "CommandLine",
        "path",
        "file_path",
        "TargetFile",
        "AbsolutePath",
        "query",
        "url",
    ]
    .iter()
    .find_map(|key| parameters.get(key)?.as_str())
    .map(|text| tether_core::session::truncate_chars(text.lines().next().unwrap_or(""), 160))
}
