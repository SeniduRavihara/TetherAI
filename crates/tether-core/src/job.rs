use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Preparing,
    Running,
    Verifying,
    AwaitingApproval,
    Publishing,
    Succeeded,
    SucceededNoPush,
    Failed,
    Canceled,
    TimedOut,
    Rejected,
}

impl JobStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobStatus::Succeeded
                | JobStatus::SucceededNoPush
                | JobStatus::Failed
                | JobStatus::Canceled
                | JobStatus::TimedOut
                | JobStatus::Rejected
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default = "default_true")]
    pub take_screenshot: bool,
    pub thread_id: Option<String>,
    pub parent_job_id: Option<String>,
    #[serde(default = "default_true")]
    pub start_preview: bool,
}

fn default_true() -> bool {
    true
}

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            model: None,
            effort: Some("medium".into()),
            conversation_id: None,
            take_screenshot: true,
            thread_id: None,
            parent_job_id: None,
            start_preview: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    #[serde(default)]
    pub patch_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub label: String,
    pub data_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalState {
    pub requested: String, // "push" | "deploy"
    pub granted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub owner_uid: String,
    pub device_id: String,
    pub project_id: String,
    pub prompt: String,
    #[serde(default)]
    pub options: JobOptions,
    pub status: JobStatus,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<DiffStat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JobError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalState>,
    #[serde(default)]
    pub cancel_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agy_conversation_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    Text,
    Tool,
    System,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEvent {
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub kind: LogKind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_job_status_terminal() {
        assert!(!JobStatus::Queued.is_terminal());
        assert!(!JobStatus::Preparing.is_terminal());
        assert!(!JobStatus::Running.is_terminal());
        assert!(!JobStatus::Verifying.is_terminal());
        assert!(!JobStatus::AwaitingApproval.is_terminal());
        assert!(!JobStatus::Publishing.is_terminal());

        assert!(JobStatus::Succeeded.is_terminal());
        assert!(JobStatus::SucceededNoPush.is_terminal());
        assert!(JobStatus::Failed.is_terminal());
        assert!(JobStatus::Canceled.is_terminal());
        assert!(JobStatus::TimedOut.is_terminal());
        assert!(JobStatus::Rejected.is_terminal());
    }

    #[test]
    fn test_job_serialization_roundtrip() {
        let job = Job {
            id: "job-123".into(),
            owner_uid: "uid-456".into(),
            device_id: "dev-789".into(),
            project_id: "test-repo".into(),
            prompt: "Make the navbar sticky".into(),
            options: JobOptions::default(),
            status: JobStatus::Queued,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            branch: Some("tether/job-123".into()),
            base_branch: Some("main".into()),
            base_commit: Some("c0ffee".into()),
            head_commit: None,
            summary: None,
            diff_stat: None,
            preview_url: None,
            screenshots: vec![],
            usage: None,
            error: None,
            approval: None,
            cancel_requested: false,
            agy_conversation_id: None,
        };

        let json = serde_json::to_string(&job).expect("serialize job");
        assert!(json.contains("\"ownerUid\":\"uid-456\""));
        assert!(json.contains("\"status\":\"queued\""));

        let deserialized: Job = serde_json::from_str(&json).expect("deserialize job");
        assert_eq!(deserialized.id, "job-123");
        assert_eq!(deserialized.status, JobStatus::Queued);
        assert_eq!(deserialized.options.effort.as_deref(), Some("medium"));
    }

    #[test]
    fn test_log_event_serialization() {
        let log = LogEvent {
            seq: 1,
            ts: Utc::now(),
            kind: LogKind::Tool,
            text: "Reading file src/main.rs".into(),
            tool_name: Some("read_file".into()),
        };

        let json = serde_json::to_string(&log).expect("serialize log");
        assert!(json.contains("\"kind\":\"tool\""));
        assert!(json.contains("\"toolName\":\"read_file\""));

        let de: LogEvent = serde_json::from_str(&json).expect("deserialize log");
        assert_eq!(de.kind, LogKind::Tool);
        assert_eq!(de.tool_name.as_deref(), Some("read_file"));
    }
}
