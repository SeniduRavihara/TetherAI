use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tether_core::error::{Result, TetherError};
use tether_core::job::DiffStat;
use tether_core::session::truncate_chars;
use tokio::process::Command;
use tracing::info;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct BranchInfo {
    pub name: String,
    pub short_sha: String,
    pub author: String,
    pub time_ago: String,
    pub commit_msg: String,
    pub is_base: bool,
    pub has_worktree: bool,
    pub worktree_path: String,
    pub diff_summary: String,
    pub diff_preview: String,
    pub tree_node: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct GitGraphNode {
    pub sha: String,
    pub short_sha: String,
    pub author: String,
    pub time_ago: String,
    pub message: String,
    pub ref_badge: String,
    pub is_head: bool,
    pub is_merge: bool,
    pub col: i32,
    pub color_idx: i32,
    pub tracks_mask: i32,
    pub has_fork_to: i32,
    pub has_merge_from: i32,
    pub diff_stat: String,
    pub diff_preview: String,
    pub branches_count: i32,
    pub all_branches: String,
}

pub struct GitManager;

/// Host git runs on files an agent has edited, so it must never run hooks or monitors
/// that the repository can point at those files (for example a tracked `.husky` folder).
fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ])
    .arg("-C")
    .arg(dir)
    .env("GIT_TERMINAL_PROMPT", "0")
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true);
    cmd
}

async fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let output = git(dir).args(args).output().await?;
    if !output.status.success() {
        return Err(TetherError::Git(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn last_line(text: &str) -> String {
    text.lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .to_string()
}

impl GitManager {
    pub async fn create_worktree(
        repo_path: &Path,
        worktree_path: &Path,
        branch_name: &str,
        base: &str,
    ) -> Result<()> {
        if let Some(parent) = worktree_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        info!("Creating worktree {worktree_path:?} on {branch_name} from {base}");
        let path = worktree_path.to_string_lossy();
        run(
            repo_path,
            &["worktree", "add", "-b", branch_name, "--", &path, base],
        )
        .await
        .map(drop)
    }

    /// Removes the checkout only. Its branch and commits stay in the repository.
    pub async fn remove_worktree(repo_path: &Path, worktree_path: &Path) -> Result<()> {
        info!("Removing worktree {worktree_path:?}");
        let path = worktree_path.to_string_lossy();
        run(repo_path, &["worktree", "remove", "--force", &path])
            .await
            .map(drop)
    }

    pub async fn get_head_commit(worktree_path: &Path) -> Result<String> {
        run(worktree_path, &["rev-parse", "HEAD"]).await
    }

    pub async fn get_base_commit(worktree_path: &Path, base: &str) -> Result<String> {
        run(
            worktree_path,
            &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        )
        .await
    }

    /// The repository's shared `.git` directory, for a checkout or a linked worktree.
    pub async fn git_dir(path: &Path) -> Result<PathBuf> {
        run(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await
        .map(PathBuf::from)
    }

    /// Stages everything and compares it with `base`.
    pub async fn get_diff_stat(worktree_path: &Path, base: &str) -> Result<DiffStat> {
        run(worktree_path, &["add", "-A"]).await?;
        let stat = run(worktree_path, &["diff", "--cached", "--stat", base]).await?;
        let mut diff = parse_shortstat(&last_line(&stat));
        diff.patch_preview = (!stat.is_empty()).then_some(stat);
        Ok(diff)
    }

    /// The full patch against `base`, shortened to `max_chars`.
    pub async fn get_patch(worktree_path: &Path, base: &str, max_chars: usize) -> Result<String> {
        let patch = run(worktree_path, &["diff", "--cached", base]).await?;
        Ok(truncate_chars(&patch, max_chars))
    }

    /// Commits all changes. Does nothing when the worktree is clean.
    pub async fn commit_changes(worktree_path: &Path, message: &str) -> Result<()> {
        run(worktree_path, &["add", "-A"]).await?;
        let clean = git(worktree_path)
            .args(["diff", "--cached", "--quiet", "HEAD"])
            .status()
            .await?
            .success();
        if clean {
            return Ok(());
        }
        run(
            worktree_path,
            &["commit", "--no-verify", "--no-gpg-sign", "-m", message],
        )
        .await
        .map(drop)
    }

    pub async fn has_remote(repo_path: &Path, name: &str) -> bool {
        run(repo_path, &["remote", "get-url", name]).await.is_ok()
    }

    pub async fn push_branch(worktree_path: &Path, remote: &str, branch: &str) -> Result<()> {
        info!("Pushing {branch} to {remote}");
        run(worktree_path, &["push", "-u", remote, branch])
            .await
            .map(drop)
    }

    pub async fn get_branches_and_graph(
        repo_path: &Path,
        base_branch: &str,
    ) -> Result<(Vec<BranchInfo>, String)> {
        // 1. Map linked worktrees
        let mut worktrees = HashMap::new();
        let wt_output = git(repo_path)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .await?;

        if wt_output.status.success() {
            let text = String::from_utf8_lossy(&wt_output.stdout);
            let mut current_wt = String::new();
            for line in text.lines() {
                if let Some(path) = line.strip_prefix("worktree ") {
                    current_wt = path.trim().to_string();
                } else if let Some(branch_ref) = line.strip_prefix("branch refs/heads/") {
                    worktrees.insert(branch_ref.trim().to_string(), current_wt.clone());
                }
            }
        }

        // 2. Fetch local branches formatted
        let branches_out = git(repo_path)
            .args([
                "for-each-ref",
                "--sort=-committerdate",
                "refs/heads/",
                "--format=%(refname:short)%1f%(objectname:short)%1f%(authorname)%1f%(committerdate:relative)%1f%(subject)",
            ])
            .output()
            .await?;

        let mut branch_list = Vec::new();
        if branches_out.status.success() {
            let text = String::from_utf8_lossy(&branches_out.stdout);
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let total = lines.len();

            for (idx, line) in lines.iter().enumerate() {
                let parts: Vec<&str> = line.split('\u{1f}').collect();
                if parts.len() < 5 {
                    continue;
                }
                let name = parts[0].trim().to_string();
                let short_sha = parts[1].trim().to_string();
                let author = parts[2].trim().to_string();
                let time_ago = parts[3].trim().to_string();
                let commit_msg = parts[4].trim().to_string();

                let is_base = name == base_branch;
                let worktree_path = worktrees.get(&name).cloned().unwrap_or_default();
                let has_worktree = !worktree_path.is_empty();

                // Diff stat comparison against base branch
                let mut diff_summary = if is_base {
                    "Base branch (0 ahead)".to_string()
                } else {
                    "No changes".to_string()
                };
                let mut diff_preview = String::new();

                if !is_base {
                    if let Ok(stat) = run(repo_path, &["diff", "--stat", base_branch, &name]).await
                    {
                        if !stat.is_empty() {
                            diff_summary = last_line(&stat);
                            diff_preview = stat;
                        }
                    }
                }

                let tree_node = if is_base {
                    "★ main".to_string()
                } else if idx == total - 1 {
                    "└── ●".to_string()
                } else {
                    "├── ●".to_string()
                };

                branch_list.push(BranchInfo {
                    name,
                    short_sha,
                    author,
                    time_ago,
                    commit_msg,
                    is_base,
                    has_worktree,
                    worktree_path,
                    diff_summary,
                    diff_preview,
                    tree_node,
                });
            }
        }

        // 3. Git log graph string
        let graph_out = git(repo_path)
            .args([
                "log",
                "--graph",
                "--color=never",
                "--oneline",
                "--decorate",
                "--all",
                "-n",
                "35",
            ])
            .output()
            .await?;

        let graph_text = if graph_out.status.success() {
            String::from_utf8_lossy(&graph_out.stdout).to_string()
        } else {
            "No git log graph available".to_string()
        };

        Ok((branch_list, graph_text))
    }

    pub async fn get_visual_git_graph(
        repo_path: &Path,
        max_commits: usize,
    ) -> Result<Vec<GitGraphNode>> {
        let max_str = max_commits.to_string();
        let log_out = git(repo_path)
            .args([
                "log",
                "--all",
                "--topo-order",
                "--format=format:%H%x1f%P%x1f%an%x1f%cr%x1f%s%x1f%D",
                "-n",
                &max_str,
            ])
            .output()
            .await?;

        if !log_out.status.success() {
            let err = String::from_utf8_lossy(&log_out.stderr);
            return Err(TetherError::Git(format!("Failed to get git log: {err}")));
        }

        let stdout = String::from_utf8_lossy(&log_out.stdout);
        let mut nodes = Vec::new();
        let mut lanes: Vec<Option<String>> = Vec::new();

        for line in stdout.lines() {
            if line.is_empty() {
                continue;
            }

            let parts: Vec<&str> = line.split('\u{1f}').collect();
            if parts.len() < 5 {
                continue;
            }

            let sha = parts[0].to_string();
            let short_sha = if sha.len() >= 7 {
                sha[..7].to_string()
            } else {
                sha.clone()
            };
            let parents_raw = parts[1].trim();
            let parents: Vec<String> = if parents_raw.is_empty() {
                Vec::new()
            } else {
                parents_raw
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect()
            };
            let author = parts[2].to_string();
            let time_ago = parts[3].to_string();
            let message = parts[4].to_string();
            let refs_raw = if parts.len() >= 6 {
                parts[5].trim()
            } else {
                ""
            };

            let mut ref_badge = String::new();
            let mut is_head = false;
            let mut all_branches: Vec<String> = Vec::new();

            if !refs_raw.is_empty() {
                if refs_raw.contains("HEAD") {
                    is_head = true;
                }
                for r in refs_raw.split(',') {
                    let r = r.trim();
                    let clean = if let Some(stripped) = r.strip_prefix("HEAD -> ") {
                        stripped
                    } else if let Some(_stripped) = r.strip_prefix("tag: ") {
                        ""
                    } else {
                        r
                    };

                    if !clean.is_empty() && !all_branches.contains(&clean.to_string()) {
                        all_branches.push(clean.to_string());
                    }
                }

                // If HEAD -> main is present, ensure it comes first
                if let Some(pos) = all_branches
                    .iter()
                    .position(|b| b == "main" || b == "master")
                {
                    if pos > 0 {
                        let main_br = all_branches.remove(pos);
                        all_branches.insert(0, main_br);
                    }
                }

                if let Some(first) = all_branches.first() {
                    ref_badge = first.clone();
                }
            }

            let branches_count = all_branches.len() as i32;
            let all_branches_str = all_branches.join(", ");

            let is_merge = parents.len() >= 2;

            // Determine column in railway track
            let mut col = -1;
            for (idx, slot) in lanes.iter().enumerate() {
                if let Some(target) = slot {
                    if target == &sha {
                        col = idx as i32;
                        break;
                    }
                }
            }

            if col == -1 {
                if let Some(idx) = lanes.iter().position(|s| s.is_none()) {
                    col = idx as i32;
                } else {
                    col = lanes.len() as i32;
                    lanes.push(None);
                }
            }

            let color_idx = col.min(4);

            // Calculate tracks mask
            let mut tracks_mask = 0i32;
            for (idx, slot) in lanes.iter().enumerate() {
                if idx < 5 && (slot.is_some() || idx as i32 == col) {
                    tracks_mask |= 1 << idx;
                }
            }

            let mut has_fork_to = -1;
            let mut has_merge_from = -1;

            // Update lanes
            if parents.is_empty() {
                if (col as usize) < lanes.len() {
                    lanes[col as usize] = None;
                }
            } else {
                let p1 = parents[0].clone();
                if (col as usize) < lanes.len() {
                    lanes[col as usize] = Some(p1);
                }

                if parents.len() >= 2 {
                    let p2 = parents[1].clone();
                    if let Some(p2_idx) = lanes.iter().position(|s| s.as_ref() == Some(&p2)) {
                        has_merge_from = p2_idx as i32;
                    } else if let Some(free_idx) = lanes.iter().position(|s| s.is_none()) {
                        lanes[free_idx] = Some(p2);
                        has_merge_from = free_idx as i32;
                    } else {
                        let new_idx = lanes.len() as i32;
                        lanes.push(Some(p2));
                        has_merge_from = new_idx;
                    }
                }
            }

            for (idx, slot) in lanes.iter().enumerate() {
                if (idx as i32) != col {
                    if let Some(target) = slot {
                        if !parents.is_empty() && target == &parents[0] {
                            has_fork_to = idx as i32;
                        }
                    }
                }
            }

            nodes.push(GitGraphNode {
                sha,
                short_sha,
                author,
                time_ago,
                message,
                ref_badge,
                is_head,
                is_merge,
                col: col.min(4),
                color_idx,
                tracks_mask,
                has_fork_to: has_fork_to.min(4),
                has_merge_from: has_merge_from.min(4),
                diff_stat: String::new(),
                diff_preview: String::new(),
                branches_count,
                all_branches: all_branches_str,
            });
        }

        Ok(nodes)
    }

    /// Summary line and patch for one commit.
    pub async fn get_commit_diff(repo_path: &Path, sha: &str) -> Result<(String, String)> {
        if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(TetherError::Validation("Invalid commit id".into()));
        }
        let stat = run(
            repo_path,
            &[
                "show",
                "--diff-merges=first-parent",
                "--stat",
                "--format=",
                sha,
            ],
        )
        .await?;
        let patch = run(
            repo_path,
            &[
                "show",
                "--diff-merges=first-parent",
                "--format=",
                "--patch",
                sha,
            ],
        )
        .await?;
        Ok((last_line(&stat), truncate_chars(&patch, 60_000)))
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
