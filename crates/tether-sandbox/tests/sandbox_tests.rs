use std::path::PathBuf;
use tether_sandbox::{SandboxBuilder, SandboxOptions};

#[tokio::test]
async fn test_sandbox_selftest_automated() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let dbus_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .and_then(|addr| addr.strip_prefix("unix:path=").map(PathBuf::from));

    let opts = SandboxOptions {
        worktree_path: temp_dir.path().to_path_buf(),
        agy_bin: PathBuf::from("/home/senu/.local/bin/agy"),
        gemini_dir: PathBuf::from("/home/senu/.gemini"),
        dbus_bus_path: dbus_bus,
        toolchain_binds: vec![PathBuf::from("/home/senu/.cargo")],
        memory_max: "4G".into(),
        tasks_max: 512,
        timeout_secs: 60,
    };

    let result = SandboxBuilder::run_selftest(&opts).await;
    assert!(
        result.is_ok(),
        "Sandbox selftest should pass cleanly: {:?}",
        result
    );
}
