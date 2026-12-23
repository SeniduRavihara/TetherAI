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
    assert_eq!(
        GitManager::git_dir(&next).await.unwrap(),
        repo_path.canonicalize().unwrap().join(".git")
    );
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

#[tokio::test]
async fn hooks_edited_by_an_agent_never_run_on_the_host() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "core.hooksPath", ".husky"]);
    git(&["commit", "-q", "--allow-empty", "-m", "a | b"]);
    let work = dir.path().join("work");
    GitManager::create_worktree(&repo, &work, "tether/x", "main")
        .await
        .unwrap();
    let marker = dir.path().join("hook-ran");
    std::fs::create_dir(work.join(".husky")).unwrap();
    for hook in ["pre-commit", "commit-msg", "post-commit"] {
        let path = work.join(".husky").join(hook);
        std::fs::write(&path, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }
    GitManager::commit_changes(&work, "edit").await.unwrap();
    assert!(!marker.exists());

    let graph = GitManager::get_visual_git_graph(&repo, 10).await.unwrap();
    assert_eq!(graph.len(), 2);
    assert_eq!(graph[1].message, "a | b");
    let (branches, _) = GitManager::get_branches_and_graph(&repo, "main")
        .await
        .unwrap();
    assert_eq!(branches.len(), 2);
    assert!(branches.iter().any(|b| b.diff_summary.contains("3 files")));
    let (stat, patch) = GitManager::get_commit_diff(&repo, &graph[0].sha)
        .await
        .unwrap();
    assert!(stat.contains("3 files") && patch.contains(".husky/pre-commit"));
    assert!(GitManager::get_commit_diff(&repo, "--output=x")
        .await
        .is_err());
}
