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
        max_tokens: None,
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
        max_tokens: None,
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
        max_tokens: None,
    };

    let err = runner.run(req, tx, cancel).await.unwrap_err();
    assert!(matches!(err, TetherError::Canceled));
}

fn request(timeout_secs: u64, max_tokens: Option<u64>) -> tether_agy::RunRequest {
    tether_agy::RunRequest {
        prompt: "x".into(),
        working_dir: "/tmp".into(),
        conversation_id: None,
        model: None,
        effort: None,
        timeout_secs,
        max_tokens,
    }
}

async fn run_script(
    script: &str,
    req: tether_agy::RunRequest,
) -> tether_core::error::Result<tether_agy::RunOutcome> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.args(["-c", script]);
    tether_agy::AgyRunner::new("/bin/sh".into())
        .run_with_command(cmd, req, tx, Default::default())
        .await
}

#[tokio::test]
async fn a_hung_agent_is_stopped() {
    let result = run_script("exec 2>&-; sleep 30", request(1, None)).await;
    assert!(matches!(
        result,
        Err(tether_core::error::TetherError::Timeout(1))
    ));
}

#[tokio::test]
async fn the_token_limit_stops_a_run() {
    let step = r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","usage":{"input_tokens":60,"output_tokens":0,"total_tokens":60}}}"#;
    let script = format!("echo '{step}'; echo '{step}'; sleep 30");
    let error = run_script(&script, request(10, Some(100)))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("120 tokens"), "{error}");
}

#[tokio::test]
async fn an_answer_that_mentions_authentication_is_not_an_auth_failure() {
    let line = r#"{"event":"result","result":{"status":"SUCCESS","response":"Added the Authentication required page"}}"#;
    let outcome = run_script(&format!("echo '{line}'"), request(10, None))
        .await
        .unwrap();
    assert_eq!(outcome.status, "SUCCESS");
}
