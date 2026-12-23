//! Newline-delimited JSON between the daemon and local clients, over a private Unix socket.
use async_trait::async_trait;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tether_core::job::{Job, JobOptions, LogEvent, Screenshot};
use tether_core::session::AgChatDetails;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::warn;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    Snapshot,
    Submit {
        project: String,
        prompt: String,
        options: JobOptions,
    },
    Cancel {
        id: String,
    },
    Decide {
        id: String,
        granted: bool,
    },
    StopPreview {
        id: String,
    },
    Logs {
        id: String,
    },
    Screenshots {
        id: String,
    },
    Selftest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Reply {
    Done,
    Submitted(String),
    Snapshot(Box<Snapshot>),
    Logs(Vec<LogEvent>),
    Screenshots(Vec<Screenshot>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Event {
    Job(Box<Job>),
    Log { job_id: String, event: LogEvent },
    Remote(RemoteState),
}

/// Whether jobs can arrive from the phone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum RemoteState {
    #[default]
    Connecting,
    Connected,
    Off(String),
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub repo: PathBuf,
    pub base_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub device: String,
    pub version: String,
    pub agent_version: String,
    pub remote: RemoteState,
    pub projects: Vec<Project>,
    /// Newest first.
    pub jobs: Vec<Job>,
    pub chats: Vec<AgChatDetails>,
}

#[derive(Serialize, Deserialize)]
struct Call {
    id: u64,
    request: Request,
}

#[derive(Serialize, Deserialize)]
enum Message {
    Reply(u64, Result<Reply, String>),
    Event(Event),
}

pub fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(
            || tether_core::config::home().join(".local/share/tether"),
            PathBuf::from,
        )
        .join("tether.sock")
}

fn line<T: Serialize>(value: &T) -> std::io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn parse<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text)
        .inspect_err(|e| warn!("Ignoring an unreadable message: {e}"))
        .ok()
}

// ---- server

#[async_trait]
pub trait Handler: Send + Sync + 'static {
    async fn handle(&self, request: Request) -> Result<Reply, String>;
}

pub struct Server {
    listener: UnixListener,
    path: PathBuf,
}

impl Server {
    /// Fails when another daemon is already listening.
    pub async fn bind(path: &Path) -> std::io::Result<Self> {
        if UnixStream::connect(path).await.is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "Another Tether daemon is already running",
            ));
        }
        let _ = std::fs::remove_file(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o600))?;
        Ok(Self {
            listener,
            path: path.into(),
        })
    }

    pub async fn serve(self, handler: Arc<dyn Handler>, events: broadcast::Sender<Event>) {
        loop {
            match self.listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(serve_client(stream, handler.clone(), events.subscribe()));
                }
                Err(e) => {
                    warn!("Could not accept a client: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn serve_client(
    stream: UnixStream,
    handler: Arc<dyn Handler>,
    mut events: broadcast::Receiver<Event>,
) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let (tx, mut replies) = mpsc::unbounded_channel();
    loop {
        let message = tokio::select! {
            request = lines.next_line() => {
                let Ok(Some(text)) = request else { return };
                if let Some(call) = parse::<Call>(&text) {
                    let (handler, tx) = (handler.clone(), tx.clone());
                    tokio::spawn(async move {
                        let _ = tx.send(Message::Reply(call.id, handler.handle(call.request).await));
                    });
                }
                continue;
            }
            Some(reply) = replies.recv() => reply,
            event = events.recv() => match event {
                Ok(event) => Message::Event(event),
                // The client missed events. Closing makes it reconnect and reload everything.
                Err(_) => return,
            },
        };
        let Ok(bytes) = line(&message) else { continue };
        if write.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

// ---- client

type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Reply, String>>>>>>;

#[derive(Clone)]
pub struct Client {
    write: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
}

impl Client {
    /// The event channel closes when the daemon goes away.
    pub async fn connect(path: &Path) -> std::io::Result<(Self, mpsc::UnboundedReceiver<Event>)> {
        let (read, write) = UnixStream::connect(path).await?.into_split();
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (tx, events) = mpsc::unbounded_channel();
        let pending = waiting.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(text)) = lines.next_line().await {
                match parse(&text) {
                    Some(Message::Event(event)) => {
                        let _ = tx.send(event);
                    }
                    Some(Message::Reply(id, result)) => {
                        let sender = pending.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
                        if let Some(sender) = sender {
                            let _ = sender.send(result);
                        }
                    }
                    None => {}
                }
            }
            // Dropping the senders fails every request that is still open.
            pending.lock().unwrap().take();
        });
        let client = Self {
            write: Arc::new(tokio::sync::Mutex::new(write)),
            waiting,
            next: Arc::default(),
        };
        Ok((client, events))
    }

    pub async fn request(&self, request: Request) -> Result<Reply, String> {
        const GONE: &str = "The Tether daemon is not running";
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match self.waiting.lock().unwrap().as_mut() {
            Some(waiting) => waiting.insert(id, tx),
            None => return Err(GONE.into()),
        };
        let bytes = line(&Call { id, request }).map_err(|e| e.to_string())?;
        let sent = self.write.lock().await.write_all(&bytes).await;
        sent.map_err(|_| GONE.to_string())?;
        rx.await.map_err(|_| GONE.to_string())?
    }
}
