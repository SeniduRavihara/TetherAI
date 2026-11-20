use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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

pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    pub fn new<P: AsRef<Path>>(base_dir: P) -> Self {
        let dir = base_dir.as_ref().join("sessions");
        let _ = fs::create_dir_all(&dir);
        Self { dir }
    }

    pub fn default_store() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());
        let base = PathBuf::from(&home).join(".local/share/tether");
        Self::new(base)
    }

    fn session_file(&self, project_id: &str) -> PathBuf {
        let safe_name = project_id.replace('/', "_").replace(':', "_");
        self.dir.join(format!("{safe_name}.json"))
    }

    pub fn get(&self, project_id: &str) -> Option<ProjectSession> {
        let file = self.session_file(project_id);
        if !file.exists() {
            // Also try alternative dot/dash normalization
            let alt = if project_id.contains('.') {
                self.session_file(&project_id.replace('.', "-"))
            } else if project_id.contains('-') {
                self.session_file(&project_id.replace('-', "."))
            } else {
                return None;
            };
            if !alt.exists() {
                return None;
            }
            let data = fs::read(alt).ok()?;
            return serde_json::from_slice(&data).ok();
        }
        let data = fs::read(file).ok()?;
        serde_json::from_slice(&data).ok()
    }

    pub fn save(&self, session: &ProjectSession) -> std::io::Result<()> {
        let _ = fs::create_dir_all(&self.dir);
        let file = self.session_file(&session.project_id);
        let data = serde_json::to_vec_pretty(session)?;
        fs::write(file, data)
    }

    pub fn reset(&self, project_id: &str) -> std::io::Result<()> {
        let file = self.session_file(project_id);
        if file.exists() {
            let _ = fs::remove_file(file);
        }
        let alt1 = self.session_file(&project_id.replace('.', "-"));
        if alt1.exists() {
            let _ = fs::remove_file(alt1);
        }
        let alt2 = self.session_file(&project_id.replace('-', "."));
        if alt2.exists() {
            let _ = fs::remove_file(alt2);
        }
        Ok(())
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
    pub status: String,
    pub turns: usize,
    pub tokens: u64,
    pub created_at: String,
}

pub fn list_recent_chats(limit: usize) -> Vec<AgChatDetails> {
    let mut chats = Vec::new();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into());

    let sessions_dir = PathBuf::from(&home).join(".local/share/tether/sessions");
    let mut project_by_conv = std::collections::HashMap::new();
    let mut branch_by_conv = std::collections::HashMap::new();

    if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            if let Ok(data) = std::fs::read(entry.path()) {
                if let Ok(sess) = serde_json::from_slice::<ProjectSession>(&data) {
                    if let Some(ref cid) = sess.conversation_id {
                        project_by_conv.insert(cid.clone(), sess.project_id.clone());
                        branch_by_conv.insert(cid.clone(), sess.branch.clone());
                    }
                }
            }
        }
    }

    let brain_dir = PathBuf::from(&home).join(".gemini/antigravity-cli/brain");
    if let Ok(entries) = std::fs::read_dir(&brain_dir) {
        let mut dir_entries: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .collect();

        dir_entries.sort_by(|a, b| {
            let m_a = a.metadata().and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let m_b = b.metadata().and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            m_b.cmp(&m_a)
        });

        for entry in dir_entries {
            if chats.len() >= limit {
                break;
            }
            let path = entry.path();
            let conv_id = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            let transcript_file = path.join(".system_generated/logs/transcript.jsonl");

            if transcript_file.exists() {
                if let Ok(content) = std::fs::read_to_string(&transcript_file) {
                    let mut user_prompt = String::new();
                    let mut created_at = String::new();
                    let mut model_name = "gemini-3.8-flash".to_string();
                    let mut step_count = 0;
                    let mut total_tokens = 0u64;

                    for line in content.lines() {
                        let trimmed = line.trim();
                        if trimmed.is_empty() { continue; }
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                            step_count += 1;
                            let v_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
                            if v_type == "USER_INPUT" && user_prompt.is_empty() {
                                if let Some(c) = v.get("content").and_then(|c| c.as_str()) {
                                    if let Some(start) = c.find("<USER_REQUEST>") {
                                        let rest = &c[start + 14..];
                                        if let Some(end) = rest.find("</USER_REQUEST>") {
                                            user_prompt = rest[..end].trim().to_string();
                                        } else {
                                            user_prompt = rest.trim().to_string();
                                        }
                                    } else {
                                        user_prompt = c.trim().to_string();
                                    }
                                }
                                if let Some(ca) = v.get("created_at").and_then(|c| c.as_str()) {
                                    created_at = ca.to_string();
                                }
                            } else if v_type == "PLANNER_RESPONSE" {
                                if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
                                    model_name = m.to_string();
                                }
                                let in_tok = v.get("input_tokens").and_then(|t| t.as_u64()).unwrap_or(0);
                                let out_tok = v.get("output_tokens").and_then(|t| t.as_u64()).unwrap_or(0);
                                total_tokens += in_tok + out_tok;
                            }
                        }
                    }

                    if !user_prompt.is_empty() {
                        let project = project_by_conv.get(&conv_id).cloned().unwrap_or_else(|| "test-repo".to_string());
                        let branch = branch_by_conv.get(&conv_id).cloned().unwrap_or_else(|| format!("tether/{}", &conv_id[..8.min(conv_id.len())]));
                        let short_id = if conv_id.len() > 14 { format!("{}…", &conv_id[..12]) } else { conv_id.clone() };

                        chats.push(AgChatDetails {
                            id: conv_id,
                            short_id,
                            project,
                            branch,
                            model: model_name,
                            prompt: user_prompt,
                            status: "SAVED".to_string(),
                            turns: step_count,
                            tokens: total_tokens,
                            created_at: if created_at.len() >= 16 { created_at[11..16].to_string() } else { "Today".to_string() },
                        });
                    }
                }
            }
        }
    }

    chats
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
