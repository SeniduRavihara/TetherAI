use chrono::Utc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSession {
    pub project_id: String,
    pub conversation_id: Option<String>,
    pub branch: String,
    pub last_commit: Option<String>,
    pub last_job_id: Option<String>,
    pub updated_at: String,
}

impl ProjectSession {
    pub fn new(project_id: &str, branch: &str) -> Self {
        Self {
            project_id: project_id.to_string(),
            conversation_id: None,
            branch: branch.to_string(),
            last_commit: None,
            last_job_id: None,
            updated_at: Utc::now().to_rfc3339(),
        }
    }
}

/// Detects if the user prompt is an explicit instruction to start/create a new chat
pub fn is_new_chat_instruction(prompt: &str) -> bool {
    let lower = prompt.trim().to_lowercase();
    let stripped = lower.trim_start_matches("hey ").trim();

    stripped == "create a new chat"
        || stripped == "start a new chat"
        || stripped == "new chat"
        || stripped == "reset chat"
        || stripped == "clear chat"
        || stripped == "/new"
        || stripped == "/reset"
        || stripped.starts_with("/new ")
        || stripped.starts_with("create a new chat")
        || stripped.starts_with("start a new chat")
        || stripped.contains("create a new chat")
        || stripped.contains("start a new chat")
}

/// Extracts formatted action commands returned by the agent in its response
pub fn extract_action_command(text: &str) -> Option<String> {
    let upper = text.to_uppercase();
    if upper.contains("[ACTION:NEW_CHAT]")
        || upper.contains("[ACTION: NEW_CHAT]")
        || upper.contains("ACTION: NEW_CHAT")
        || upper.contains("[ACTION:RESET_CHAT]")
    {
        return Some("NEW_CHAT".into());
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgChatDetails {
    pub id: String,
    pub short_id: String,
    pub project: String,
    pub branch: String,
    pub model: String,
    pub prompt: String,
    pub snippet: String,
    pub status: String,
    pub turns: usize,
    pub tokens: u64,
    pub created_at: String,
}

/// Shortens text to at most `max` characters without splitting a multi-byte character.
pub fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Short, display-only form of a conversation id.
pub fn short_id(id: &str) -> String {
    if id.chars().count() > 14 {
        truncate_chars(id, 12)
    } else {
        id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_chat_instruction() {
        assert!(is_new_chat_instruction("create a new chat"));
        assert!(is_new_chat_instruction("hey create a new chat"));
        assert!(is_new_chat_instruction("start a new chat"));
        assert!(is_new_chat_instruction("/new"));
        assert!(!is_new_chat_instruction("update index.html title"));
    }

    #[test]
    fn truncation_is_safe_for_sinhala_text() {
        let text = "මුල් පිටුවේ මාතෘකාව වෙනස් කරන්න".repeat(5);
        let short = truncate_chars(&text, 85);
        assert_eq!(short.chars().count(), 86);
        assert_eq!(truncate_chars("short", 85), "short");
        assert_eq!(short_id("0123456789abcdef"), "0123456789ab…");
    }

    #[test]
    fn test_extract_action_command() {
        assert_eq!(
            extract_action_command("I will start fresh. [ACTION:NEW_CHAT]"),
            Some("NEW_CHAT".into())
        );
        assert_eq!(
            extract_action_command("Session reset confirmed. [ACTION: NEW_CHAT]"),
            Some("NEW_CHAT".into())
        );
        assert_eq!(extract_action_command("Nothing here"), None);
    }
}
