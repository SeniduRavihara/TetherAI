use std::path::Path;
use tether_core::error::{Result, TetherError};
use tether_core::job::DiffStat;
use tokio::process::Command;
use tracing::{debug, info};

pub struct GitManager;

impl GitManager {
    pub async fn create_worktree(
        repo_path: &Path,
        worktree_path: &Path,
        branch_name: &str,
        base_branch: &str,
    ) -> Result<()> {
        if let Some(parent) = worktree_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        info!(
            "Creating git worktree at {:?} on branch {} (from {})",
            worktree_path, branch_name, base_branch
        );

        let output = Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .arg("worktree")
            .arg("add")
            .arg(worktree_path)
            .arg("-b")
            .arg(branch_name)
            .arg(base_branch)
            .output()
            .await?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(TetherError::Git(format!(
                "Failed to create worktree: {err}"
            )));
        }

        Ok(())
    }

    pub async fn remove_worktree(repo_path: &Path, worktree_path: &Path) -> Result<()> {
        info!("Removing git worktree at {:?}", worktree_path);
        let output = Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .arg("worktree")
            .arg("remove")
            .arg("--force")
            .arg(worktree_path)
            .output()
            .await?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            debug!("Git worktree remove notice: {err}");
            // Also attempt direct filesystem cleanup if worktree command complained
            let _ = tokio::fs::remove_dir_all(worktree_path).await;
        }

        Ok(())
    }

    pub async fn get_head_commit(worktree_path: &Path) -> Result<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree_path)
            .arg("rev-parse")
            .arg("HEAD")
            .output()
            .await?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(TetherError::Git(format!(
                "Failed to get HEAD commit: {err}"
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub async fn get_base_commit(worktree_path: &Path, base_branch: &str) -> Result<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree_path)
            .arg("rev-parse")
            .arg(base_branch)
            .output()
            .await?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(TetherError::Git(format!(
                "Failed to get base commit: {err}"
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub async fn get_diff_stat(worktree_path: &Path, base_branch: &str) -> Result<DiffStat> {
        // First get shortstat
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree_path)
            .arg("diff")
            .arg("--shortstat")
            .arg(base_branch)
            .output()
            .await?;

        let mut diff_stat = DiffStat::default();
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            diff_stat = parse_shortstat(&text);
        }

        // Get compact diff preview (up to first 50 lines)
        let patch_output = Command::new("git")
            .arg("-C")
            .arg(worktree_path)
            .arg("diff")
            .arg("--stat")
            .arg(base_branch)
            .output()
            .await?;

        if patch_output.status.success() {
            let preview = String::from_utf8_lossy(&patch_output.stdout)
                .trim()
                .to_string();
            if !preview.is_empty() {
                diff_stat.patch_preview = Some(preview);
            }
        }

        Ok(diff_stat)
    }

    pub async fn push_branch(worktree_path: &Path, remote: &str, branch: &str) -> Result<()> {
        info!("Pushing branch {} to remote {}", branch, remote);
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree_path)
            .arg("push")
            .arg("-u")
            .arg(remote)
            .arg(branch)
            .output()
            .await?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(TetherError::Git(format!("Failed to push branch: {err}")));
        }

        Ok(())
    }
}

fn parse_shortstat(text: &str) -> DiffStat {
    let mut stat = DiffStat::default();
    // Example: " 3 files changed, 24 insertions(+), 8 deletions(-)"
    for part in text.split(',') {
        let part = part.trim();
        if part.contains("file") {
            if let Some(num) = part
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<usize>().ok())
            {
                stat.files_changed = num;
            }
        } else if part.contains("insertion") {
            if let Some(num) = part
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<usize>().ok())
            {
                stat.insertions = num;
            }
        } else if part.contains("deletion") {
            if let Some(num) = part
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<usize>().ok())
            {
                stat.deletions = num;
            }
        }
    }
    stat
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_shortstat() {
        let stat = parse_shortstat(" 3 files changed, 24 insertions(+), 8 deletions(-)");
        assert_eq!(stat.files_changed, 3);
        assert_eq!(stat.insertions, 24);
        assert_eq!(stat.deletions, 8);
    }
}
