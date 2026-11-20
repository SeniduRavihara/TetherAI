use async_trait::async_trait;
use std::path::PathBuf;
use tether_agy::{AgentEvent, AgentRunner, RunOutcome, RunRequest};
use tether_core::error::{Result, TetherError};
use tether_core::job::TokenUsage;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub struct FakeAgyRunner {
    pub simulate_auth_error: bool,
    pub simulate_cancellation: bool,
}

#[async_trait]
impl AgentRunner for FakeAgyRunner {
    async fn run(
        &self,
        _req: RunRequest,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<RunOutcome> {
        if self.simulate_auth_error {
            let _ = event_tx.send(AgentEvent::AuthRequired).await;
            return Err(TetherError::AuthRequired);
        }

        if self.simulate_cancellation {
            cancel.cancel();
            return Err(TetherError::Canceled);
        }

        // 1. Init
        let _ = event_tx
            .send(AgentEvent::Init {
                conversation_id: "fake-conv-1".into(),
                tools: vec!["read_file".into(), "edit_file".into()],
                permission_mode: Some("always-proceed".into()),
            })
            .await;

        // 2. Stream deltas
        let _ = event_tx
            .send(AgentEvent::TextDelta {
                delta: "Updating the codebase...".into(),
            })
            .await;

        // 3. Tool call
        let _ = event_tx
            .send(AgentEvent::ToolCall {
                tool_name: "edit_file".into(),
                parameters: Some(serde_json::json!({"path": "index.html"})),
            })
            .await;

        // 4. Step done
        let _ = event_tx
            .send(AgentEvent::StepDone {
                step_index: 1,
                duration_seconds: Some(1.2),
                usage: Some(TokenUsage {
                    input_tokens: 1500,
                    output_tokens: 100,
                    thinking_tokens: 50,
                    total_tokens: 1600,
                }),
            })
            .await;

        // 5. Result
        let _ = event_tx
            .send(AgentEvent::Result {
                status: "SUCCESS".into(),
                response: "Code successfully updated".into(),
                usage: Some(TokenUsage {
                    input_tokens: 1500,
                    output_tokens: 100,
                    thinking_tokens: 50,
                    total_tokens: 1600,
                }),
            })
            .await;

        Ok(RunOutcome {
            conversation_id: Some("fake-conv-1".into()),
            status: "SUCCESS".into(),
            response: "Code successfully updated".into(),
            usage: Some(TokenUsage {
                input_tokens: 1500,
                output_tokens: 100,
                thinking_tokens: 50,
                total_tokens: 1600,
            }),
            action_command: None,
        })
    }
}

#[tokio::test]
async fn test_fake_runner_success() {
    let runner = FakeAgyRunner {
        simulate_auth_error: false,
        simulate_cancellation: false,
    };

    let (tx, mut rx) = mpsc::channel(10);
    let cancel = CancellationToken::new();

    let req = RunRequest {
        prompt: "Test prompt".into(),
        working_dir: PathBuf::from("/tmp"),
        conversation_id: None,
        model: None,
        effort: None,
        timeout_secs: 60,
    };

    let outcome = runner.run(req, tx, cancel).await.expect("fake run success");
    assert_eq!(outcome.status, "SUCCESS");
    assert_eq!(outcome.conversation_id.as_deref(), Some("fake-conv-1"));
    assert_eq!(outcome.usage.unwrap().total_tokens, 1600);

    // Verify events received
    let mut event_count = 0;
    while let Ok(event) = rx.try_recv() {
        event_count += 1;
        if let AgentEvent::ToolCall { tool_name, .. } = event {
            assert_eq!(tool_name, "edit_file");
        }
    }
    assert_eq!(event_count, 5);
}

#[tokio::test]
async fn test_fake_runner_auth_error() {
    let runner = FakeAgyRunner {
        simulate_auth_error: true,
        simulate_cancellation: false,
    };

    let (tx, _rx) = mpsc::channel(10);
    let cancel = CancellationToken::new();

    let req = RunRequest {
        prompt: "Test prompt".into(),
        working_dir: PathBuf::from("/tmp"),
        conversation_id: None,
        model: None,
        effort: None,
        timeout_secs: 60,
    };

    let err = runner.run(req, tx, cancel).await.unwrap_err();
    assert!(matches!(err, TetherError::AuthRequired));
}

#[tokio::test]
async fn test_fake_runner_cancellation() {
    let runner = FakeAgyRunner {
        simulate_auth_error: false,
        simulate_cancellation: true,
    };

    let (tx, _rx) = mpsc::channel(10);
    let cancel = CancellationToken::new();

    let req = RunRequest {
        prompt: "Test prompt".into(),
        working_dir: PathBuf::from("/tmp"),
        conversation_id: None,
        model: None,
        effort: None,
        timeout_secs: 60,
    };

    let err = runner.run(req, tx, cancel).await.unwrap_err();
    assert!(matches!(err, TetherError::Canceled));
}
