use crate::job::{Job, LogEvent, Screenshot};
use crate::session::{short_id, truncate_chars, AgChatDetails, ProjectSession};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};

static IMPORT_TRANSCRIPTS: Once = Once::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: i64,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub tokens: i64,
    pub created_at: String,
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    db_path: PathBuf,
}

impl Database {
    /// Opens the default Tether SQLite database at ~/.local/share/tether/tether.db
    pub fn open_default() -> Result<Self> {
        let home = crate::config::home();
        let dir = PathBuf::from(&home).join(".local/share/tether");
        fs::create_dir_all(&dir)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let db = Self::open_path(dir.join("tether.db"))?;
        // Reading every transcript is slow, so import them once per process.
        IMPORT_TRANSCRIPTS.call_once(|| {
            db.import_transcripts(&PathBuf::from(&home).join(".gemini/antigravity-cli/brain"));
        });
        Ok(db)
    }

    /// Opens or creates an SQLite database at the specified path
    pub fn open_path<P: AsRef<Path>>(path: P) -> Result<Self> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(&db_path)?;

        // Performance & integrity pragmas
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path,
        };

        db.init_schema()?;
        if let Some(parent) = db.db_path.parent() {
            db.import_sessions(&parent.join("sessions"));
        }
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// Creates in-memory SQLite database for unit tests
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: PathBuf::from(":memory:"),
        };

        db.init_schema()?;
        Ok(db)
    }

    /// Initializes tables and indexes
    pub fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS project_sessions (
                project_id TEXT PRIMARY KEY,
                conversation_id TEXT,
                branch TEXT NOT NULL,
                last_commit TEXT,
                last_job_id TEXT,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS chats (
                id TEXT PRIMARY KEY,
                short_id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                branch TEXT NOT NULL,
                model TEXT NOT NULL,
                prompt TEXT NOT NULL,
                snippet TEXT NOT NULL,
                status TEXT NOT NULL,
                turns INTEGER NOT NULL DEFAULT 0,
                tokens INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS chat_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                tokens INTEGER DEFAULT 0,
                created_at TEXT NOT NULL,
                FOREIGN KEY(chat_id) REFERENCES chats(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                status TEXT NOT NULL,
                created_ms INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_jobs_created ON jobs(created_ms DESC);

            CREATE TABLE IF NOT EXISTS job_logs (
                job_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                data TEXT NOT NULL,
                PRIMARY KEY (job_id, seq)
            );

            CREATE TABLE IF NOT EXISTS job_screenshots (
                job_id TEXT NOT NULL,
                label TEXT NOT NULL,
                data_uri TEXT NOT NULL,
                PRIMARY KEY (job_id, label)
            );

            CREATE INDEX IF NOT EXISTS idx_chats_project ON chats(project_id);
            CREATE INDEX IF NOT EXISTS idx_chats_updated ON chats(updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_chat_messages_chat ON chat_messages(chat_id);
            CREATE INDEX IF NOT EXISTS idx_chat_messages_created ON chat_messages(created_at ASC);",
        )?;
        Ok(())
    }

    // --- Jobs ---

    pub fn save_job(&self, job: &Job) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO jobs (id, project_id, status, created_ms, data) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
            params![
                job.id,
                job.project_id,
                job.status.name(),
                job.created_at.timestamp_millis(),
                to_json(job)?
            ],
        )?;
        Ok(())
    }

    pub fn get_job(&self, id: &str) -> Result<Option<Job>> {
        Ok(self
            .query_json("SELECT data FROM jobs WHERE id = ?1", params![id])?
            .pop())
    }

    /// Newest first.
    pub fn list_jobs(&self, limit: usize) -> Result<Vec<Job>> {
        self.query_json(
            "SELECT data FROM jobs ORDER BY created_ms DESC LIMIT ?1",
            params![limit as i64],
        )
    }

    pub fn jobs_since(&self, since: DateTime<Utc>) -> Result<Vec<Job>> {
        self.query_json(
            "SELECT data FROM jobs WHERE created_ms >= ?1 ORDER BY created_ms",
            params![since.timestamp_millis()],
        )
    }

    pub fn append_log(&self, job_id: &str, event: &LogEvent) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT OR REPLACE INTO job_logs (job_id, seq, data) VALUES (?1, ?2, ?3)",
            params![job_id, event.seq as i64, to_json(event)?],
        )?;
        Ok(())
    }

    pub fn next_log_seq(&self, job_id: &str) -> Result<u64> {
        self.conn.lock().unwrap().query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM job_logs WHERE job_id = ?1",
            params![job_id],
            |row| row.get::<_, i64>(0).map(|n| n as u64),
        )
    }

    pub fn get_logs(&self, job_id: &str) -> Result<Vec<LogEvent>> {
        self.query_json(
            "SELECT data FROM job_logs WHERE job_id = ?1 ORDER BY seq",
            params![job_id],
        )
    }

    pub fn save_screenshot(&self, job_id: &str, shot: &Screenshot) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT OR REPLACE INTO job_screenshots (job_id, label, data_uri) VALUES (?1, ?2, ?3)",
            params![job_id, shot.label, shot.data_uri],
        )?;
        Ok(())
    }

    pub fn get_screenshots(&self, job_id: &str) -> Result<Vec<Screenshot>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT label, data_uri FROM job_screenshots WHERE job_id = ?1 ORDER BY label",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            Ok(Screenshot {
                label: row.get(0)?,
                data_uri: row.get(1)?,
            })
        })?;
        rows.collect()
    }

    /// Reads JSON rows, skipping any that an older or newer version wrote differently.
    fn query_json<T: serde::de::DeserializeOwned>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<T>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params, |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            if let Ok(item) = serde_json::from_str(&row?) {
                items.push(item);
            }
        }
        Ok(items)
    }

    // --- Session Operations ---

    pub fn get_session(&self, project_id: &str) -> Result<Option<ProjectSession>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT project_id, conversation_id, branch, last_commit, last_job_id, updated_at
             FROM project_sessions WHERE project_id = ?1",
        )?;

        let sess = stmt
            .query_row(params![project_id], |row| {
                Ok(ProjectSession {
                    project_id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    branch: row.get(2)?,
                    last_commit: row.get(3)?,
                    last_job_id: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .optional()?;

        Ok(sess)
    }

    pub fn save_session(&self, session: &ProjectSession) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project_sessions (project_id, conversation_id, branch, last_commit, last_job_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(project_id) DO UPDATE SET
                conversation_id = excluded.conversation_id,
                branch = excluded.branch,
                last_commit = excluded.last_commit,
                last_job_id = excluded.last_job_id,
                updated_at = excluded.updated_at",
            params![
                session.project_id,
                session.conversation_id,
                session.branch,
                session.last_commit,
                session.last_job_id,
                session.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn reset_session(&self, project_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM project_sessions WHERE project_id = ?1",
            params![project_id],
        )?;
        Ok(())
    }

    // --- Chat Operations ---

    /// Records one run. A repeated id adds to that chat's totals and keeps its first prompt.
    pub fn record_run(&self, chat: &AgChatDetails) -> Result<()> {
        self.write_chat(
            chat,
            "branch = excluded.branch,
             model = excluded.model,
             status = excluded.status,
             project_id = excluded.project_id,
             turns = chats.turns + excluded.turns,
             tokens = chats.tokens + excluded.tokens,
             updated_at = excluded.updated_at",
        )
    }

    fn write_chat(&self, chat: &AgChatDetails, on_conflict: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let created = if chat.created_at.is_empty() {
            &now
        } else {
            &chat.created_at
        };
        self.conn.lock().unwrap().execute(
            &format!(
                "INSERT INTO chats (id, short_id, project_id, branch, model, prompt, snippet, status, turns, tokens, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET {on_conflict}"
            ),
            params![
                chat.id,
                short_id(&chat.id),
                chat.project,
                chat.branch,
                chat.model,
                chat.prompt,
                truncate_chars(&chat.prompt, 85),
                chat.status,
                chat.turns as i64,
                chat.tokens as i64,
                created,
                if on_conflict.contains("updated_at") { &now } else { created },
            ],
        )?;
        Ok(())
    }

    pub fn list_chats(&self, project_id: Option<&str>, limit: usize) -> Result<Vec<AgChatDetails>> {
        let conn = self.conn.lock().unwrap();
        let mut query = "SELECT id, short_id, project_id, branch, model, prompt, snippet, status, turns, tokens, created_at
                         FROM chats ".to_string();

        if project_id.is_some() {
            query.push_str("WHERE project_id = ?2 ");
        }
        query.push_str("ORDER BY updated_at DESC, created_at DESC LIMIT ?1");

        let mut stmt = conn.prepare(&query)?;

        let rows = if let Some(pid) = project_id {
            stmt.query_map(params![limit as i64, pid], Self::map_chat_row)?
        } else {
            stmt.query_map(params![limit as i64], Self::map_chat_row)?
        };

        let mut chats = Vec::new();
        for chat in rows {
            chats.push(chat?);
        }
        Ok(chats)
    }

    fn map_chat_row(row: &rusqlite::Row) -> Result<AgChatDetails> {
        let turns: i64 = row.get(8)?;
        let tokens: i64 = row.get(9)?;
        Ok(AgChatDetails {
            id: row.get(0)?,
            short_id: row.get(1)?,
            project: row.get(2)?,
            branch: row.get(3)?,
            model: row.get(4)?,
            prompt: row.get(5)?,
            snippet: row.get(6)?,
            status: row.get(7)?,
            turns: turns as usize,
            tokens: tokens as u64,
            created_at: row.get(10)?,
        })
    }

    pub fn get_chat(&self, chat_id: &str) -> Result<Option<AgChatDetails>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, short_id, project_id, branch, model, prompt, snippet, status, turns, tokens, created_at
             FROM chats WHERE id = ?1",
        )?;

        let chat = stmt
            .query_row(params![chat_id], Self::map_chat_row)
            .optional()?;
        Ok(chat)
    }

    // --- Message Operations ---

    pub fn add_message(&self, chat_id: &str, role: &str, content: &str, tokens: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO chat_messages (chat_id, role, content, tokens, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![chat_id, role, content, tokens, now],
        )?;

        conn.execute(
            "UPDATE chats SET updated_at = ?2 WHERE id = ?1",
            params![chat_id, now],
        )?;

        Ok(())
    }

    pub fn get_messages(&self, chat_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, chat_id, role, content, tokens, created_at
             FROM chat_messages WHERE chat_id = ?1 ORDER BY id ASC",
        )?;

        let rows = stmt.query_map(params![chat_id], |row| {
            Ok(ChatMessage {
                id: row.get(0)?,
                chat_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                tokens: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;

        let mut msgs = Vec::new();
        for msg in rows {
            msgs.push(msg?);
        }
        Ok(msgs)
    }

    /// Imports JSON sessions written before SQLite. Rows already in the database win.
    fn import_sessions(&self, dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let session = fs::read(entry.path())
                .ok()
                .and_then(|data| serde_json::from_slice::<ProjectSession>(&data).ok());
            if let Some(session) = session {
                if let Ok(None) = self.get_session(&session.project_id) {
                    let _ = self.save_session(&session);
                }
            }
        }
    }

    /// Imports Antigravity transcripts without changing chats Tether already recorded.
    fn import_transcripts(&self, brain: &Path) {
        let Ok(entries) = fs::read_dir(brain) else {
            return;
        };
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().to_string();
            let path = entry.path().join(".system_generated/logs/transcript.jsonl");
            let Ok(content) = fs::read_to_string(path) else {
                continue;
            };
            if let Some(mut chat) = parse_transcript(id, &content) {
                if let Some((project, branch)) = self.session_for_chat(&chat.id) {
                    chat.project = project;
                    chat.branch = branch;
                }
                let _ = self.write_chat(&chat, "model = chats.model");
            }
        }
    }

    fn session_for_chat(&self, chat_id: &str) -> Option<(String, String)> {
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT project_id, branch FROM project_sessions WHERE conversation_id = ?1",
                params![chat_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()
    }
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn parse_transcript(id: String, content: &str) -> Option<AgChatDetails> {
    let mut chat = AgChatDetails {
        short_id: short_id(&id),
        id,
        project: "unknown".into(),
        status: "SAVED".into(),
        ..Default::default()
    };
    for value in content
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
    {
        let text = |key: &str| value.get(key).and_then(|v| v.as_str());
        let number = |key: &str| value.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
        match text("type") {
            Some("USER_INPUT") => {
                chat.turns += 1;
                if chat.prompt.is_empty() {
                    let raw = text("content").unwrap_or_default();
                    let body = raw.split_once("<USER_REQUEST>").map_or(raw, |(_, r)| r);
                    let body = body.split_once("</USER_REQUEST>").map_or(body, |(b, _)| b);
                    chat.prompt = crate::system_prompt::strip_context(body).to_string();
                    chat.created_at = text("created_at").unwrap_or_default().to_string();
                }
            }
            Some("PLANNER_RESPONSE") => {
                if let Some(model) = text("model") {
                    chat.model = model.to_string();
                }
                chat.tokens += number("input_tokens") + number("output_tokens");
            }
            _ => {}
        }
    }
    chat.snippet = truncate_chars(&chat.prompt, 85);
    (!chat.prompt.is_empty()).then_some(chat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sqlite_sessions() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.get_session("test-repo").unwrap().is_none());

        let session = ProjectSession {
            project_id: "test-repo".into(),
            conversation_id: Some("conv-123".into()),
            branch: "tether/test-branch".into(),
            last_commit: Some("abcdef1".into()),
            last_job_id: Some("job-1".into()),
            updated_at: "2026-11-20T17:00:00Z".into(),
        };

        db.save_session(&session).unwrap();
        let loaded = db
            .get_session("test-repo")
            .unwrap()
            .expect("session should exist");
        assert_eq!(loaded.project_id, "test-repo");
        assert_eq!(loaded.conversation_id.as_deref(), Some("conv-123"));

        db.reset_session("test-repo").unwrap();
        assert!(db.get_session("test-repo").unwrap().is_none());
    }

    #[test]
    fn test_sqlite_chats_and_messages() {
        let db = Database::open_in_memory().unwrap();

        let chat = AgChatDetails {
            id: "chat-xyz".into(),
            short_id: "chat-xyz".into(),
            project: "test-repo".into(),
            branch: "main".into(),
            model: "gemini-3.8-flash".into(),
            prompt: "Refactor database module".into(),
            snippet: "Refactor database module".into(),
            status: "SUCCESS".into(),
            turns: 1,
            tokens: 1500,
            created_at: "2026-11-20T17:00:00Z".into(),
        };

        db.record_run(&chat).unwrap();
        assert_eq!(db.list_chats(None, 10).unwrap().len(), 1);
        db.record_run(&chat).unwrap();
        let total = db.get_chat("chat-xyz").unwrap().unwrap();
        assert_eq!((total.turns, total.tokens), (2, 3000));

        let chats = db.list_chats(Some("test-repo"), 10).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].prompt, "Refactor database module");

        db.add_message("chat-xyz", "user", "Refactor database module", 200)
            .unwrap();
        db.add_message("chat-xyz", "agent", "Database refactored successfully", 300)
            .unwrap();

        let messages = db.get_messages("chat-xyz").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[1].role, "agent");
    }

    #[test]
    fn importing_a_transcript_never_overwrites_a_recorded_chat() {
        let brain = tempfile::tempdir().unwrap();
        for id in ["known", "new"] {
            let logs = brain.path().join(id).join(".system_generated/logs");
            fs::create_dir_all(&logs).unwrap();
            let prompt = "මාතෘකාව වෙනස් කරන්න ".repeat(10);
            let line = serde_json::json!({"type": "USER_INPUT", "content": format!("<USER_REQUEST>{prompt}</USER_REQUEST>")});
            fs::write(logs.join("transcript.jsonl"), line.to_string()).unwrap();
        }
        let db = Database::open_in_memory().unwrap();
        db.record_run(&AgChatDetails {
            id: "known".into(),
            project: "shop".into(),
            branch: "tether/1".into(),
            prompt: "original".into(),
            turns: 1,
            ..Default::default()
        })
        .unwrap();
        db.import_transcripts(brain.path());
        let known = db.get_chat("known").unwrap().unwrap();
        assert_eq!(
            (known.project.as_str(), known.prompt.as_str()),
            ("shop", "original")
        );
        assert_eq!(db.get_chat("new").unwrap().unwrap().project, "unknown");
    }
}
