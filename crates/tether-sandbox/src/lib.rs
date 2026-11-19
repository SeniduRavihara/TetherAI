use std::path::{Path, PathBuf};
use tether_core::error::{Result, TetherError};
use tokio::process::Command;
use tracing::info;

pub struct SandboxOptions {
    pub worktree_path: PathBuf,
    pub agy_bin: PathBuf,
    pub gemini_dir: PathBuf,
    pub dbus_bus_path: Option<PathBuf>,
    pub toolchain_binds: Vec<PathBuf>,
    pub memory_max: String,
    pub tasks_max: u32,
    pub timeout_secs: u64,
}

pub struct SandboxBuilder;

impl SandboxBuilder {
    /// Builds a Command wrapped in bubblewrap (and optionally systemd-run)
    pub fn build_bwrap_command(opts: &SandboxOptions, inner_cmd: &[String]) -> Command {
        let mut cmd = Command::new("bwrap");

        // Isolation flags
        cmd.arg("--unshare-all")
            .arg("--share-net")
            .arg("--die-with-parent")
            .arg("--new-session")
            .arg("--cap-drop")
            .arg("ALL")
            .arg("--clearenv");

        // System directories (read-only)
        cmd.arg("--ro-bind")
            .arg("/usr")
            .arg("/usr")
            .arg("--symlink")
            .arg("usr/lib")
            .arg("/lib")
            .arg("--symlink")
            .arg("usr/lib64")
            .arg("/lib64")
            .arg("--symlink")
            .arg("usr/bin")
            .arg("/bin");

        // Essential networking & certs
        if Path::new("/etc/resolv.conf").exists() {
            cmd.arg("--ro-bind")
                .arg("/etc/resolv.conf")
                .arg("/etc/resolv.conf");
        }
        if Path::new("/etc/ssl").exists() {
            cmd.arg("--ro-bind").arg("/etc/ssl").arg("/etc/ssl");
        }
        if Path::new("/etc/pki").exists() {
            cmd.arg("--ro-bind").arg("/etc/pki").arg("/etc/pki");
        }

        // Ephemeral proc, dev, tmp
        cmd.arg("--proc")
            .arg("/proc")
            .arg("--dev")
            .arg("/dev")
            .arg("--tmpfs")
            .arg("/tmp");

        // Sandboxed Home directory (ephemeral tmpfs)
        cmd.arg("--dir")
            .arg("/home/senu")
            .arg("--dir")
            .arg("/home/senu/.local/bin");

        // Bind agy binary
        cmd.arg("--ro-bind")
            .arg(&opts.agy_bin)
            .arg("/home/senu/.local/bin/agy");

        // Bind ~/.gemini credentials & settings
        if opts.gemini_dir.exists() {
            cmd.arg("--bind")
                .arg(&opts.gemini_dir)
                .arg("/home/senu/.gemini");
        }

        // Bind D-Bus session bus if present (required on Linux for Secret Service auth)
        if let Some(ref dbus) = opts.dbus_bus_path {
            if dbus.exists() {
                cmd.arg("--ro-bind").arg(dbus).arg(dbus);
            }
        }

        // Toolchain binds (e.g., ~/.cargo, ~/.nvm)
        for tb in &opts.toolchain_binds {
            if tb.exists() {
                let target = PathBuf::from("/home/senu").join(
                    tb.strip_prefix(std::env::var("HOME").unwrap_or_else(|_| "/home/senu".into()))
                        .unwrap_or(tb),
                );
                cmd.arg("--ro-bind").arg(tb).arg(target);
            }
        }

        // Dedicated worktree (read-write)
        cmd.arg("--bind")
            .arg(&opts.worktree_path)
            .arg("/work")
            .arg("--chdir")
            .arg("/work");

        // Controlled environment variables
        cmd.arg("--setenv")
            .arg("HOME")
            .arg("/home/senu")
            .arg("--setenv")
            .arg("USER")
            .arg("senu")
            .arg("--setenv")
            .arg("PATH")
            .arg("/home/senu/.local/bin:/usr/bin:/bin");

        if let Some(ref dbus) = opts.dbus_bus_path {
            cmd.arg("--setenv")
                .arg("DBUS_SESSION_BUS_ADDRESS")
                .arg(format!("unix:path={}", dbus.display()));
        }

        // Inner command
        for arg in inner_cmd {
            cmd.arg(arg);
        }

        cmd
    }

    /// Run the sandbox selftest to verify security boundaries
    pub async fn run_selftest(opts: &SandboxOptions) -> Result<()> {
        info!("Running sandbox security selftest...");

        // 1. Verify ~/.ssh is inaccessible
        let test1 = Self::build_bwrap_command(opts, &["ls".into(), "/home/senu/.ssh".into()])
            .output()
            .await?;

        if test1.status.success() {
            return Err(TetherError::Sandbox(
                "SECURITY VIOLATION: Sandbox was able to access ~/.ssh!".into(),
            ));
        }

        // 2. Verify write protection outside /work
        let test2 =
            Self::build_bwrap_command(opts, &["touch".into(), "/usr/malicious_write_test".into()])
                .output()
                .await?;

        if test2.status.success() {
            return Err(TetherError::Sandbox(
                "SECURITY VIOLATION: Sandbox was able to write to /usr!".into(),
            ));
        }

        // 3. Verify /work is writable
        let test3 = Self::build_bwrap_command(opts, &["touch".into(), "/work/.selftest_ok".into()])
            .output()
            .await?;

        if !test3.status.success() {
            return Err(TetherError::Sandbox(
                "Sandbox failed: /work is not writable".into(),
            ));
        }

        // Clean up test file
        let _ = tokio::fs::remove_file(opts.worktree_path.join(".selftest_ok")).await;

        info!("All sandbox selftests passed successfully!");
        Ok(())
    }
}
