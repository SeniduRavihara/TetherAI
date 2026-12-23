use std::path::Path;
use std::process::Stdio;
use tether_sandbox::{AgentAccess, DbusProxy, SandboxBuilder, SandboxOptions};

fn options(worktree: &Path) -> SandboxOptions {
    SandboxOptions {
        worktree_path: worktree.to_path_buf(),
        git_dir: None,
        agent: None,
        toolchain_binds: vec![],
        npm_cache: None,
        memory_max: "128M".into(),
        tasks_max: 64,
    }
}

/// CI runners have no systemd user session; everywhere else these must run.
async fn available() -> bool {
    let ok = tokio::process::Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success());
    if !ok {
        assert!(
            std::env::var_os("CI").is_some(),
            "systemd user session required"
        );
        eprintln!("Skipping: no systemd user session");
    }
    ok
}

async fn sh(opts: &SandboxOptions, script: &str) -> std::process::Output {
    SandboxBuilder::build_command(opts, &["/bin/sh".into(), "-c".into(), script.into()])
        .output()
        .await
        .unwrap()
}

#[tokio::test]
async fn boundaries_hold() {
    if !available().await {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".git"), "gitdir: /nowhere").unwrap();
    SandboxBuilder::run_selftest(&options(dir.path()))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_sandbox_that_cannot_start_fails_the_selftest() {
    let opts = options(Path::new("/does/not/exist"));
    assert!(SandboxBuilder::run_selftest(&opts).await.is_err());
}

#[tokio::test]
async fn memory_limit_is_enforced() {
    if !available().await {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = sh(
        &options(dir.path()),
        "head -c 400M /dev/zero | tail -c 390M | wc -c",
    )
    .await;
    assert_ne!(String::from_utf8_lossy(&out.stdout).trim(), "408944640");
}

#[tokio::test]
async fn registry_credentials_are_hidden() {
    if !available().await {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    std::fs::write(tools.path().join("credentials.toml"), "token").unwrap();
    std::fs::write(tools.path().join("config.toml"), "ok").unwrap();
    let mut opts = options(dir.path());
    opts.toolchain_binds = vec![tools.path().to_path_buf()];
    let out = sh(&opts, &format!("cat {}/*.toml", tools.path().display())).await;
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok");
}

#[tokio::test]
async fn agent_state_is_writable_but_host_settings_are_not() {
    if !available().await {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let gemini = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let cli = gemini.path().join("antigravity-cli");
    std::fs::create_dir_all(cli.join("brain")).unwrap();
    std::fs::write(cli.join("settings.json"), "{}").unwrap();
    let mut opts = options(dir.path());
    opts.agent = Some(AgentAccess {
        agy_bin: "/usr/bin/true".into(),
        gemini_dir: gemini.path().to_path_buf(),
        dbus_socket: None,
    });
    let script = format!(
        "touch {0}/brain/ok; echo bad > {0}/settings.json; mv {0}/settings.json {0}/x; true",
        cli.display()
    );
    sh(&opts, &script).await;
    assert!(cli.join("brain/ok").exists());
    assert_eq!(
        std::fs::read_to_string(cli.join("settings.json")).unwrap(),
        "{}"
    );
}

#[tokio::test]
async fn proxied_bus_cannot_reach_systemd() {
    if !available().await || !Path::new("/usr/bin/busctl").exists() {
        return;
    }
    let Some(proxy) = DbusProxy::start().await.unwrap() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut opts = options(dir.path());
    opts.agent = Some(AgentAccess {
        agy_bin: "/usr/bin/true".into(),
        gemini_dir: "/does/not/exist".into(),
        dbus_socket: Some(proxy.socket()),
    });
    let call = |args: &str| format!("busctl --address=unix:path=/tmp/tether-bus call {args}");
    // The bus itself answers, so the failure below is the filter and not a broken socket.
    let bus = "org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus GetId";
    let bus = sh(&opts, &call(bus)).await;
    assert!(
        bus.status.success(),
        "{}",
        String::from_utf8_lossy(&bus.stderr)
    );
    let systemd = "org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager GetDefaultTarget";
    let systemd = sh(&opts, &call(systemd)).await;
    assert!(!systemd.status.success());
}
