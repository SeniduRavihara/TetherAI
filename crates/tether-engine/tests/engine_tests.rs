//! Whole jobs in the real sandbox, with a script in place of the agent.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tether_core::config::AppConfig;
use tether_core::db::Database;
use tether_core::job::{Job, JobOptions, JobStatus};
use tether_engine::Engine;

const AGENT: &str = r#"#!/bin/sh
case "$*" in
  *SLEEP*) sleep 60 ;;
  *NOTHING*) ;;
  *BREAK*) echo partial > partial.txt; echo '{"event":"result","result":{"status":"ERROR","response":"broken"}}'; exit 0 ;;
  *) echo "edit" >> page.txt ;;
esac
case "$*" in *"--conversation conv-1"*) echo resumed >> page.txt ;; esac
echo '{"event":"init","conversation_id":"conv-1","init":{}}'
echo '{"event":"step_update","step_update":{"step_index":1,"text_delta":"Working"}}'
echo '{"event":"step_update","step_update":{"step_index":2,"tool_name":"run","tool_input":{"command":"ls"}}}'
case "$*" in *SHOW*) show=" [ACTION:PREVIEW]" ;; esac
echo '{"event":"result","result":{"status":"SUCCESS","response":"All done'"$show"'","usage":{"input_tokens":60,"output_tokens":40,"total_tokens":100}}}'
"#;

struct World {
    dir: tempfile::TempDir,
    config: AppConfig,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().into()
}

impl World {
    /// `None` on CI machines without a systemd user session.
    fn new(remote: bool) -> Option<Self> {
        let session = Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect", "true"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !session {
            assert!(
                std::env::var_os("CI").is_some(),
                "systemd user session required"
            );
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        std::fs::write(repo.join("page.txt"), "start\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        if remote {
            let origin = dir.path().join("origin.git");
            git(dir.path(), &["init", "-q", "--bare", "origin.git"]);
            git(
                &repo,
                &["remote", "add", "origin", origin.to_str().unwrap()],
            );
        }
        let agy = dir.path().join("agy");
        std::fs::write(&agy, AGENT).unwrap();
        std::fs::set_permissions(&agy, PermissionsExt::from_mode(0o755)).unwrap();
        let config = toml::from_str(&format!(
            r#"
            [device]
            id = "test"
            [firebase]
            project_id = "none"
            service_account_key = "/none"
            [agy]
            binary = "{root}/agy"
            [sandbox]
            jobs_dir = "{root}/jobs"
            [preview]
            tunnel = false
            screenshots = false
            [projects.app]
            repo = "{root}/repo"
            "#,
            root = dir.path().display()
        ))
        .unwrap();
        Some(Self { dir, config })
    }

    fn engine(&self) -> Engine {
        let db = Database::open_path(self.dir.path().join("tether.db")).unwrap();
        Engine::new(self.config.clone(), db, vec![])
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }
}

async fn wait(engine: &Engine, id: &str, done: impl Fn(&Job) -> bool) -> Job {
    for _ in 0..300 {
        let job = engine.db().get_job(id).unwrap().unwrap();
        if done(&job) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {:?}", engine.db().get_job(id).unwrap());
}

async fn run(engine: &Engine, job: Job) -> Job {
    let id = job.id.clone();
    engine.submit(job).await.unwrap();
    wait(engine, &id, |j| {
        j.status.is_terminal() || j.status == JobStatus::AwaitingApproval
    })
    .await
}

fn job(prompt: &str) -> Job {
    Job::new("app", prompt, JobOptions::default())
}

#[tokio::test]
async fn approval_pushes_and_a_follow_up_continues_the_work() {
    let Some(world) = World::new(true) else {
        return;
    };
    let engine = world.engine();
    let first = run(&engine, job("Edit the page")).await;
    assert_eq!(
        first.status,
        JobStatus::AwaitingApproval,
        "{:?}",
        first.error
    );
    assert_eq!(first.summary.as_deref(), Some("All done"));
    assert_eq!(first.diff_stat.as_ref().unwrap().files_changed, 1);
    let logs = engine.db().get_logs(&first.id).unwrap();
    assert!(logs.iter().any(|l| l.text == "Working"));
    assert!(logs.iter().any(|l| l.text == "run: ls"));

    // The user's own checkout is untouched, and nothing is pushed before approval.
    assert_eq!(
        std::fs::read_to_string(world.repo().join("page.txt")).unwrap(),
        "start\n"
    );
    let origin = world.dir.path().join("origin.git");
    assert_eq!(git(&origin, &["branch"]), "");

    let mut next = job("Edit again");
    next.options.parent_job_id = Some(first.id.clone());
    next.options.thread_id = Some(first.id.clone());
    let next = run(&engine, next).await;
    let page = git(
        &world.repo(),
        &[
            "show",
            &format!("{}:page.txt", next.branch.as_ref().unwrap()),
        ],
    );
    assert_eq!(page, "start\nedit\nedit\nresumed");
    assert_eq!(next.diff_stat.as_ref().unwrap().insertions, 2);

    engine.decide(&next.id, false).unwrap();
    wait(&engine, &next.id, |j| {
        j.status == JobStatus::SucceededNoPush
    })
    .await;
    engine.decide(&first.id, true).unwrap();
    wait(&engine, &first.id, |j| j.status == JobStatus::Succeeded).await;
    assert!(git(&origin, &["branch"]).contains(&first.id));
    assert!(!git(&origin, &["branch"]).contains(&next.id));
    assert!(engine.decide(&first.id, true).is_err());
}

#[tokio::test]
async fn a_failed_run_keeps_partial_work_and_no_change_needs_no_approval() {
    let Some(world) = World::new(true) else {
        return;
    };
    let engine = world.engine();
    let failed = run(&engine, job("BREAK")).await;
    assert_eq!(failed.status, JobStatus::Failed);
    assert!(!failed.resumable);
    let branch = failed.branch.unwrap();
    assert_eq!(
        git(&world.repo(), &["show", &format!("{branch}:partial.txt")]),
        "partial"
    );

    let same = run(&engine, job("NOTHING")).await;
    assert_eq!(same.status, JobStatus::Succeeded);
}

#[tokio::test]
async fn cancel_stops_a_run_and_frees_the_queue() {
    let Some(world) = World::new(false) else {
        return;
    };
    let engine = world.engine();
    let slow = job("SLEEP");
    let id = slow.id.clone();
    engine.submit(slow).await.unwrap();
    wait(&engine, &id, |j| j.status == JobStatus::Running).await;
    let queued = job("Edit");
    let queued_id = queued.id.clone();
    engine.submit(queued).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        engine.db().get_job(&queued_id).unwrap().unwrap().status,
        JobStatus::Queued
    );
    assert!(engine.cancel(&id));
    wait(&engine, &id, |j| j.status == JobStatus::Canceled).await;
    // Without a remote there is nothing to approve.
    wait(&engine, &queued_id, |j| {
        j.status == JobStatus::SucceededNoPush
    })
    .await;
}

#[tokio::test]
async fn limits_and_foreign_parents_are_refused() {
    let Some(mut world) = World::new(false) else {
        return;
    };
    world.config.limits.max_jobs_per_hour = 2;
    let engine = world.engine();
    let unknown = run(&engine, Job::new("nope", "x", JobOptions::default())).await;
    assert_eq!(unknown.status, JobStatus::Rejected);
    let first = run(&engine, job("Edit")).await;
    let mut foreign = job("Edit");
    foreign.owner_uid = "someone-else".into();
    foreign.options.parent_job_id = Some(first.id.clone());
    foreign.options.thread_id = Some(first.id.clone());
    let foreign = run(&engine, foreign).await;
    assert!(foreign
        .error
        .unwrap()
        .message
        .contains("another conversation"));
    let third = run(&engine, job("Edit")).await;
    assert!(third.error.unwrap().message.contains("2 jobs per hour"));

    world.config.limits.max_jobs_per_hour = 100;
    world.config.limits.daily_token_budget = 100;
    let over = run(&world.engine(), job("Edit")).await;
    assert!(over.error.unwrap().message.contains("daily budget"));
    let mut bad = job("Edit");
    bad.id = "../escape".into();
    assert!(engine.submit(bad).await.is_err());
}

#[tokio::test]
async fn a_restart_keeps_approvals_and_fails_interrupted_runs() {
    let Some(world) = World::new(true) else {
        return;
    };
    let waiting = run(&world.engine(), job("Edit")).await;
    let mut interrupted = job("Edit");
    interrupted.status = JobStatus::Running;
    let engine = world.engine();
    engine.db().save_job(&interrupted).unwrap();
    engine.recover().await.unwrap();
    let failed = wait(&engine, &interrupted.id, |j| j.status.is_terminal()).await;
    assert_eq!(failed.error.unwrap().code, "interrupted");
    engine.decide(&waiting.id, true).unwrap();
    wait(&engine, &waiting.id, |j| j.status == JobStatus::Succeeded).await;

    // Old checkouts go away; the branch stays.
    let mut old = engine.db().get_job(&waiting.id).unwrap().unwrap();
    old.finished_at = Some(chrono::Utc::now() - chrono::Duration::days(3));
    engine.db().save_job(&old).unwrap();
    let checkout = world.dir.path().join("jobs").join(&old.id);
    assert!(checkout.exists());
    engine.clean_up().await.unwrap();
    assert!(!checkout.exists());
    assert!(git(&world.repo(), &["branch"]).contains(&old.id));
}

#[tokio::test]
async fn the_preview_serves_the_edited_page_from_the_sandbox() {
    let Some(mut world) = World::new(true) else {
        return;
    };
    let project = world.config.projects.get_mut("app").unwrap();
    project.dev_cmd = Some("python3 -m http.server {PORT} --bind 127.0.0.1".into());
    let engine = world.engine();
    let done = run(&engine, job("Edit")).await;
    let url = done.local_preview_url.expect("preview");
    let port = url.rsplit(':').next().unwrap();
    let get = || {
        Command::new("curl")
            .args([
                "-sf",
                "--max-time",
                "3",
                &format!("http://127.0.0.1:{port}/page.txt"),
            ])
            .output()
            .unwrap()
    };
    assert_eq!(String::from_utf8_lossy(&get().stdout), "start\nedit\n");
    engine.stop_preview(&done.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !get().status.success(),
        "the server must stop with its preview"
    );
    assert!(engine
        .db()
        .get_job(&done.id)
        .unwrap()
        .unwrap()
        .local_preview_url
        .is_none());
}

#[tokio::test]
async fn asking_to_see_the_app_starts_a_preview_without_a_change() {
    let Some(mut world) = World::new(true) else {
        return;
    };
    let failed = run(&world.engine(), job("NOTHING SHOW")).await;
    assert_eq!(failed.status, JobStatus::Succeeded);
    let answer = failed.summary.unwrap();
    assert!(answer.starts_with("All done\n"), "{answer}");
    assert!(answer.contains("no dev_cmd"), "{answer}");

    let project = world.config.projects.get_mut("app").unwrap();
    project.dev_cmd = Some("python3 -m http.server {PORT} --bind 127.0.0.1".into());
    let engine = world.engine();
    let quiet = run(&engine, job("NOTHING")).await;
    assert!(quiet.local_preview_url.is_none());
    let shown = run(&engine, job("NOTHING SHOW")).await;
    assert_eq!(shown.status, JobStatus::Succeeded);
    assert_eq!(shown.summary.as_deref(), Some("All done"));
    assert!(shown.local_preview_url.is_some());
    engine.stop_preview(&shown.id).await.unwrap();
}
