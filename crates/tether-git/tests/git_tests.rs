use std::process::Command;
use tether_git::GitManager;

#[tokio::test]
async fn test_git_worktree_lifecycle_and_diff() {
    let repo_dir = tempfile::tempdir().expect("create temp repo");
    let repo_path = repo_dir.path();

    // 1. Initialize git repo and make first commit
    assert!(Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(repo_path)
        .status()
        .expect("git init")
        .success());

    assert!(Command::new("git")
        .args(["config", "user.name", "Tether Test"])
        .current_dir(repo_path)
        .status()
        .expect("git config user.name")
        .success());

    assert!(Command::new("git")
        .args(["config", "user.email", "test@tether.ai"])
        .current_dir(repo_path)
        .status()
        .expect("git config user.email")
        .success());

    tokio::fs::write(repo_path.join("file.txt"), "Initial content\n")
        .await
        .expect("write file");

    assert!(Command::new("git")
        .args(["add", "file.txt"])
        .current_dir(repo_path)
        .status()
        .expect("git add")
        .success());

    assert!(Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(repo_path)
        .status()
        .expect("git commit")
        .success());

    let worktree_dir = tempfile::tempdir().expect("create worktree dir");
    let worktree_path = worktree_dir.path().join("worktree_1");

    // 2. Create worktree on branch tether/test-job
    GitManager::create_worktree(repo_path, &worktree_path, "tether/test-job", "main")
        .await
        .expect("create worktree");

    let base_commit = GitManager::get_base_commit(&worktree_path, "main")
        .await
        .expect("get base commit");
    assert!(!base_commit.is_empty());

    // 3. Modify file inside worktree
    tokio::fs::write(
        worktree_path.join("file.txt"),
        "Initial content\nAdded line in worktree\n",
    )
    .await
    .expect("modify file");

    // 4. Check diff stat
    let diff = GitManager::get_diff_stat(&worktree_path, "main")
        .await
        .expect("get diff stat");
    assert_eq!(diff.files_changed, 1);
    assert_eq!(diff.insertions, 1);
    assert_eq!(diff.deletions, 0);

    // A follow-up starts at the prior turn's saved revision, while its preview stays intact.
    GitManager::commit_changes(&worktree_path, "first edit")
        .await
        .unwrap();
    let previous = GitManager::get_head_commit(&worktree_path).await.unwrap();
    let next = worktree_dir.path().join("followup");
    GitManager::create_worktree(repo_path, &next, "tether/followup", &previous)
        .await
        .unwrap();
    let first_revision = tokio::fs::read_to_string(next.join("file.txt"))
        .await
        .unwrap();
    assert!(first_revision.contains("Added line"));
    tokio::fs::write(
        next.join("file.txt"),
        format!("{first_revision}Follow-up edit\n"),
    )
    .await
    .unwrap();
    let diff = GitManager::get_diff_stat(&next, &previous).await.unwrap();
    assert_eq!(diff.insertions, 1);
    assert_eq!(
        tokio::fs::read_to_string(worktree_path.join("file.txt"))
            .await
            .unwrap(),
        first_revision
    );
    GitManager::remove_worktree(repo_path, &next).await.unwrap();

    // 5. Remove worktree
    GitManager::remove_worktree(repo_path, &worktree_path)
        .await
        .expect("remove worktree");
    assert!(!worktree_path.exists());
}
