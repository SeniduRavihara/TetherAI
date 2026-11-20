// Host-owned checkpoints live outside the agent's writable worktree.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tether_core::job::Job;

#[derive(Serialize, Deserialize)]
pub struct Checkpoint {
    pub thread: String,
    pub owner: String,
    pub project: String,
    pub device: String,
    pub commit: String,
    pub conversation: String,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub async fn parent(dir: &Path, job: &Job) -> Result<Option<Checkpoint>> {
    ensure!(valid_id(&job.id), "Invalid turn identifier");
    let Some(parent) = &job.options.parent_job_id else {
        ensure!(
            job.options
                .thread_id
                .as_ref()
                .is_none_or(|id| id == &job.id),
            "Invalid conversation root"
        );
        return Ok(None);
    };
    ensure!(valid_id(parent), "Invalid previous turn");
    let path = dir.join(".conversations").join(parent);
    if !path.exists() {
        return Ok(None);
    }
    let data = match tokio::fs::read(&path).await {
        Ok(d) => d,
        Err(_) => return Ok(None),
    };
    let state: Checkpoint = match serde_json::from_slice(&data) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    ensure!(
        Some(&state.thread) == job.options.thread_id.as_ref()
            && state.owner == job.owner_uid
            && state.project == job.project_id
            && state.device == job.device_id,
        "Conversation does not belong to this workspace"
    );
    Ok(Some(state))
}

pub async fn save(dir: &Path, job: &Job, commit: String, conversation: String) -> Result<()> {
    let state = Checkpoint {
        thread: job
            .options
            .thread_id
            .clone()
            .unwrap_or_else(|| job.id.clone()),
        owner: job.owner_uid.clone(),
        project: job.project_id.clone(),
        device: job.device_id.clone(),
        commit,
        conversation,
    };
    let dir = dir.join(".conversations");
    tokio::fs::create_dir_all(&dir).await?;
    let temp = dir.join(format!("{}.tmp", job.id));
    tokio::fs::write(&temp, serde_json::to_vec(&state)?).await?;
    tokio::fs::rename(temp, dir.join(&job.id)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn resumes_only_the_matching_owners_project_and_thread() {
        let dir = tempfile::tempdir().unwrap();
        let mut job: Job = serde_json::from_value(json!({
            "id":"first", "ownerUid":"alice", "deviceId":"laptop", "projectId":"app",
            "prompt":"Update the title", "status":"queued", "createdAt":"2026-01-01T00:00:00Z"
        }))
        .unwrap();
        assert!(parent(dir.path(), &job).await.unwrap().is_none());
        save(dir.path(), &job, "title-commit".into(), "agent-chat".into())
            .await
            .unwrap();
        job.id = "second".into();
        job.options.parent_job_id = Some("first".into());
        job.options.thread_id = Some("first".into());
        let state = parent(dir.path(), &job).await.unwrap().unwrap();
        assert_eq!(
            (state.commit.as_str(), state.conversation.as_str()),
            ("title-commit", "agent-chat")
        );
        job.owner_uid = "bob".into();
        assert!(parent(dir.path(), &job).await.is_err());
        job.owner_uid = "alice".into();
        job.project_id = "another-project".into();
        assert!(parent(dir.path(), &job).await.is_err());
        job.project_id = "app".into();
        job.options.thread_id = Some("another-thread".into());
        assert!(parent(dir.path(), &job).await.is_err());
        job.options.parent_job_id = Some("../first".into());
        assert!(parent(dir.path(), &job).await.is_err());
    }
}
