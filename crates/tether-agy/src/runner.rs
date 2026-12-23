use crate::event::{AgentEvent, RunOutcome, RunRequest};
use crate::parser::parse_stream_line;
use async_trait::async_trait;
use std::path::PathBuf;
use std::process::Stdio;
use tether_core::error::{Result, TetherError};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

#[async_trait]
pub trait AgentRunner: Send + Sync {
    async fn run(
        &self,
        req: RunRequest,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<RunOutcome>;
}

pub struct AgyRunner {
    pub binary: PathBuf,
}

impl AgyRunner {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn build_args(&self, req: &RunRequest) -> Vec<String> {
        let mut args = vec![
            "-p".to_string(),
            req.prompt.clone(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--sandbox".to_string(),
            "--dangerously-skip-permissions".to_string(),
            "--print-timeout".to_string(),
            format!("{}s", req.timeout_secs),
        ];

        if let Some(ref conv) = req.conversation_id {
            args.push("--conversation".to_string());
            args.push(conv.clone());
        }
        if let Some(ref model) = req.model {
            if !model.is_empty() {
                args.push("--model".to_string());
                args.push(model.clone());
            }
        }
        if let Some(ref effort) = req.effort {
            if !effort.is_empty() {
                args.push("--effort".to_string());
                args.push(effort.clone());
            }
        }

        args
    }

    pub fn build_command(&self, req: &RunRequest) -> Command {
        let mut cmd = Command::new(&self.binary);
        cmd.args(self.build_args(req))
            .current_dir(&req.working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    pub async fn run_with_command(
        &self,
        cmd: Command,
        req: RunRequest,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<RunOutcome> {
        // The agent has its own time limit; this one still applies if it hangs.
        let secs = req.timeout_secs;
        let limit = std::time::Duration::from_secs(secs);
        match tokio::time::timeout(limit, self.drive(cmd, req, event_tx, cancel)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(TetherError::Timeout(secs)),
        }
    }

    async fn drive(
        &self,
        mut cmd: Command,
        req: RunRequest,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<RunOutcome> {
        info!("Starting agent in {:?}", req.working_dir);

        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| TetherError::Agent(format!("Failed to spawn agent: {e}")))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| TetherError::Agent("Missing stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| TetherError::Agent("Missing stderr".into()))?;

        let mut stdout_reader = BufReader::new(stdout).lines();
        let mut stderr_reader = BufReader::new(stderr).lines();

        let mut conversation_id = req.conversation_id.clone();
        let mut final_status = "UNKNOWN".to_string();
        let mut final_response = String::new();
        let mut final_usage = None;
        let mut auth_required = false;
        let mut tokens = 0u64;
        let mut stderr_open = true;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    warn!("Agent cancellation requested, killing child process");
                    let _ = child.kill().await;
                    return Err(TetherError::Canceled);
                }
                line = stdout_reader.next_line() => {
                    match line {
                        Ok(Some(l)) => {
                            debug!("agent stdout: {}", l);
                            if let Some(event) = parse_stream_line(&l) {
                                match &event {
                                    AgentEvent::Init { conversation_id: id, .. } => {
                                        if !id.is_empty() { conversation_id = Some(id.clone()); }
                                    }
                                    AgentEvent::Result { status, response, usage } => {
                                        final_status = status.clone();
                                        final_response = response.clone();
                                        final_usage = usage.clone();
                                    }
                                    AgentEvent::AuthRequired => {
                                        auth_required = true;
                                    }
                                    AgentEvent::StepDone { usage: Some(usage), .. } => {
                                        tokens += usage.total_tokens;
                                        if let Some(max) = req.max_tokens.filter(|max| tokens > *max) {
                                            let _ = child.kill().await;
                                            return Err(TetherError::Agent(format!(
                                                "Stopped after using {tokens} tokens (limit {max})"
                                            )));
                                        }
                                    }
                                    _ => {}
                                }
                                let _ = event_tx.send(event).await;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            error!("Error reading agent stdout: {e}");
                            break;
                        }
                    }
                }
                line = stderr_reader.next_line(), if stderr_open => {
                    match line {
                        Ok(Some(l)) => {
                            debug!("agent stderr: {}", l);
                            if l.contains("Authentication required") {
                                auth_required = true;
                                let _ = event_tx.send(AgentEvent::AuthRequired).await;
                            } else {
                                let _ = event_tx.send(AgentEvent::Notice { message: l }).await;
                            }
                        }
                        Ok(None) | Err(_) => stderr_open = false,
                    }
                }
            }
        }

        let status = child
            .wait()
            .await
            .map_err(|e| TetherError::Agent(format!("Failed waiting for agent: {e}")))?;

        if auth_required {
            return Err(TetherError::AuthRequired);
        }

        if !status.success() && final_status == "UNKNOWN" {
            final_status = format!("EXIT_{}", status.code().unwrap_or(-1));
        }

        let action_command = tether_core::session::extract_action_command(&final_response);

        Ok(RunOutcome {
            conversation_id,
            status: final_status,
            response: final_response,
            usage: final_usage,
            action_command,
        })
    }
}

#[async_trait]
impl AgentRunner for AgyRunner {
    async fn run(
        &self,
        req: RunRequest,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<RunOutcome> {
        let cmd = self.build_command(&req);
        self.run_with_command(cmd, req, event_tx, cancel).await
    }
}
