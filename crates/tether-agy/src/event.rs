use serde::{Deserialize, Serialize};
use tether_core::job::TokenUsage;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Init {
        conversation_id: String,
        tools: Vec<String>,
        permission_mode: Option<String>,
    },
    StepStart {
        step_index: usize,
        step_type: String,
    },
    TextDelta {
        delta: String,
    },
    ToolCall {
        tool_name: String,
        parameters: Option<serde_json::Value>,
    },
    ToolResult {
        tool_name: String,
        output: Option<serde_json::Value>,
    },
    StepDone {
        step_index: usize,
        duration_seconds: Option<f64>,
        usage: Option<TokenUsage>,
    },
    Result {
        status: String,
        response: String,
        usage: Option<TokenUsage>,
    },
    AuthRequired,
    Notice {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub prompt: String,
    pub working_dir: std::path::PathBuf,
    pub conversation_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout_secs: u64,
    /// Stops the run once its completed steps have used this many tokens.
    pub max_tokens: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub conversation_id: Option<String>,
    pub status: String,
    pub response: String,
    pub usage: Option<TokenUsage>,
    pub action_command: Option<String>,
}
