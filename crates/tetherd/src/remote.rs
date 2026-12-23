//! Connects the engine to the owner's phone through Firestore.
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tether_core::config::AppConfig;
use tether_core::error::Result;
use tether_core::job::{Job, JobError, JobSource, JobStatus, LogEvent, Screenshot};
use tether_engine::{Engine, JobSink};
use tether_firebase::FirebaseClient;
use tether_ipc::{Event, RemoteState};
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

const POLL: Duration = Duration::from_secs(3);

/// The current state, plus a way to tell local clients when it changes.
#[derive(Clone)]
pub struct State(Arc<Mutex<RemoteState>>, broadcast::Sender<Event>);

impl State {
    pub fn new(events: broadcast::Sender<Event>) -> Self {
        Self(Arc::default(), events)
    }

    pub fn get(&self) -> RemoteState {
        self.0.lock().unwrap().clone()
    }

    pub fn set(&self, state: RemoteState) {
        let mut current = self.0.lock().unwrap();
        if *current != state {
            info!("Phone connection: {state:?}");
            *current = state.clone();
            let _ = self.1.send(Event::Remote(state));
        }
    }
}

/// The client, or the reason that phone access is off.
pub fn connect(config: &AppConfig) -> std::result::Result<Arc<FirebaseClient>, String> {
    if config.device.owner_uid.is_empty() {
        return Err(
            "Not paired. Sign in on your phone, then run the pairing command it shows.".into(),
        );
    }
    let key: &Path = &config.firebase.service_account_key;
    FirebaseClient::new(&config.firebase.project_id, key)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

enum Write {
    Job(Box<Job>),
    Log(String, LogEvent),
    Screenshot(String, usize, Screenshot),
    Notify {
        owner: String,
        title: &'static str,
        body: String,
        thread: String,
    },
}

/// What to tell the phone about a change, if it deserves an interruption.
fn news(before: Option<JobStatus>, now: JobStatus) -> Option<&'static str> {
    if before == Some(now) {
        return None;
    }
    // The owner has just answered on the phone and is looking at it.
    let answered = matches!(
        before,
        Some(JobStatus::AwaitingApproval | JobStatus::Publishing)
    );
    match now {
        JobStatus::AwaitingApproval => Some("Ready for your approval"),
        JobStatus::Succeeded | JobStatus::SucceededNoPush if !answered => Some("Done"),
        JobStatus::Failed => Some("Failed"),
        JobStatus::TimedOut => Some("Timed out"),
        _ => None,
    }
}

/// Queues writes so that a slow connection never slows down a job.
pub struct FirebaseSink {
    queue: mpsc::UnboundedSender<Write>,
    shots: Mutex<HashMap<String, usize>>,
    statuses: Mutex<HashMap<String, JobStatus>>,
}

impl FirebaseSink {
    pub fn new(client: Arc<FirebaseClient>) -> Self {
        let (queue, mut writes) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(write) = writes.recv().await {
                let result = match &write {
                    Write::Job(job) => client.write_job(job).await,
                    Write::Log(id, event) => client.append_log(id, event).await,
                    Write::Screenshot(id, n, shot) => client.save_screenshot(id, *n, shot).await,
                    Write::Notify {
                        owner,
                        title,
                        body,
                        thread,
                    } => client.notify(owner, title, body, thread).await,
                };
                if let Err(e) = result {
                    warn!("Could not update the phone: {e}");
                }
            }
        });
        Self {
            queue,
            shots: Mutex::default(),
            statuses: Mutex::default(),
        }
    }
}

#[async_trait]
impl JobSink for FirebaseSink {
    async fn job_changed(&self, job: &Job) {
        // The daemon already claimed the job; writing "queued" again would offer it twice.
        if job.source == JobSource::Remote && job.status != JobStatus::Queued {
            let _ = self.queue.send(Write::Job(Box::new(job.clone())));
            let before = self
                .statuses
                .lock()
                .unwrap()
                .insert(job.id.clone(), job.status);
            if let Some(title) = news(before, job.status) {
                let _ = self.queue.send(Write::Notify {
                    owner: job.owner_uid.clone(),
                    title,
                    body: format!("{}: {}", job.project_id, job.prompt),
                    thread: job.thread_id().into(),
                });
            }
        }
    }

    async fn log(&self, job: &Job, event: &LogEvent) {
        if job.source == JobSource::Remote {
            let _ = self.queue.send(Write::Log(job.id.clone(), event.clone()));
        }
    }

    async fn screenshot(&self, job: &Job, shot: &Screenshot) {
        if job.source == JobSource::Remote {
            let mut shots = self.shots.lock().unwrap();
            let index = shots.entry(job.id.clone()).or_default();
            let _ = self
                .queue
                .send(Write::Screenshot(job.id.clone(), *index, shot.clone()));
            *index += 1;
        }
    }
}

pub async fn heartbeat(
    client: &FirebaseClient,
    config: &AppConfig,
    status: &str,
    agent_version: &str,
) -> Result<()> {
    client
        .send_heartbeat(
            &config.device.id,
            &config.device.owner_uid,
            status,
            agent_version,
            &config.project_names(),
        )
        .await
}

pub async fn run(engine: Engine, client: Arc<FirebaseClient>, state: State, agent_version: String) {
    let config = engine.config().clone();
    let beat = Duration::from_secs(config.firebase.heartbeat_secs.max(15));
    let mut last_beat: Option<Instant> = None;
    let mut checked: HashMap<String, Instant> = HashMap::new();
    let mut tick = tokio::time::interval(POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let result = async {
            if last_beat.is_none_or(|t| t.elapsed() >= beat) {
                heartbeat(&client, &config, "online", &agent_version).await?;
                last_beat = Some(Instant::now());
            }
            accept_jobs(&engine, &client).await?;
            apply_decisions(&engine, &client, &mut checked).await
        }
        .await;
        state.set(match result {
            Ok(()) => RemoteState::Connected,
            Err(e) => RemoteState::Error(e.to_string()),
        });
    }
}

async fn accept_jobs(engine: &Engine, client: &FirebaseClient) -> Result<()> {
    let device = &engine.config().device;
    for job in client.queued_jobs(&device.id, &device.owner_uid).await? {
        if !client.claim_job(&job.id).await? {
            continue;
        }
        info!("Accepted job {} for {}", job.id, job.project_id);
        if let Err(e) = engine.submit(job.clone()).await {
            let failed = Job {
                status: JobStatus::Rejected,
                finished_at: Some(chrono::Utc::now()),
                error: Some(JobError {
                    code: "rejected".into(),
                    message: e.to_string(),
                }),
                ..job
            };
            client.write_job(&failed).await?;
        }
    }
    Ok(())
}

/// Reads cancel and approval taps for unfinished jobs, less often once a job has waited a while.
async fn apply_decisions(
    engine: &Engine,
    client: &FirebaseClient,
    checked: &mut HashMap<String, Instant>,
) -> Result<()> {
    let jobs = engine.db().list_jobs(100).unwrap_or_default();
    let open: Vec<_> = jobs
        .into_iter()
        .filter(|j| j.source == JobSource::Remote && !j.status.is_terminal())
        .collect();
    checked.retain(|id, _| open.iter().any(|j| j.id == *id));
    for job in open {
        let waited = job.finished_at.map(|t| chrono::Utc::now() - t);
        let every = match waited {
            Some(t) if t > chrono::Duration::minutes(15) => Duration::from_secs(20),
            _ => POLL,
        };
        if checked.get(&job.id).is_some_and(|t| t.elapsed() < every) {
            continue;
        }
        checked.insert(job.id.clone(), Instant::now());
        let decision = client.decision(&job.id).await?;
        if decision.cancel {
            engine.cancel(&job.id);
        } else if let (JobStatus::AwaitingApproval, Some(granted)) = (job.status, decision.approval)
        {
            if let Err(e) = engine.decide(&job.id, granted) {
                warn!("Could not apply the decision for {}: {e}", job.id);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_news_interrupts() {
        use JobStatus::*;
        assert!(news(Some(Verifying), AwaitingApproval).is_some());
        assert!(news(Some(AwaitingApproval), AwaitingApproval).is_none());
        assert!(news(Some(Running), Succeeded).is_some());
        assert!(news(Some(Publishing), Succeeded).is_none());
        assert!(news(Some(AwaitingApproval), SucceededNoPush).is_none());
        assert!(news(Some(Publishing), Failed).is_some());
        assert!(news(None, Running).is_none());
        assert!(news(Some(Running), Canceled).is_none());
    }
}
