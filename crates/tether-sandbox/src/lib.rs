//! Runs untrusted commands in bubblewrap, inside a systemd scope that enforces resource limits.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tether_core::error::{Result, TetherError};
use tokio::process::{Child, Command};
use tracing::info;

/// What only the coding agent needs. Previews and install commands never receive it.
#[derive(Debug, Clone)]
pub struct AgentAccess {
    pub agy_bin: PathBuf,
    pub gemini_dir: PathBuf,
    /// Socket of a filtering [`DbusProxy`], never the real session bus.
    pub dbus_socket: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SandboxOptions {
    pub worktree_path: PathBuf,
    /// The repository's `.git` directory, mounted read-only so `git status` and `git diff` work.
    pub git_dir: Option<PathBuf>,
    pub agent: Option<AgentAccess>,
    pub toolchain_binds: Vec<PathBuf>,
    /// Downloads kept between installs. It is Tether's own folder, never the user's npm cache.
    pub npm_cache: Option<PathBuf>,
    pub memory_max: String,
    pub tasks_max: u32,
}

/// A D-Bus proxy that exposes only the Secret Service, which `agy` uses to sign in.
/// The real bus would let a job ask systemd to start processes outside the sandbox.
pub struct DbusProxy {
    _child: Child,
    dir: PathBuf,
}

impl DbusProxy {
    pub async fn start() -> Result<Option<Self>> {
        let Ok(address) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
            return Ok(None);
        };
        let runtime =
            std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        // Socket paths are limited to 108 bytes, so keep the name short.
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = runtime.join(format!("tether-bus-{}", &id[..12]));
        std::fs::create_dir(&dir)?;
        let socket = dir.join("bus");
        let child = Command::new("xdg-dbus-proxy")
            .arg(address)
            .arg(&socket)
            .args(["--filter", "--talk=org.freedesktop.secrets"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(TetherError::Sandbox(format!(
                    "xdg-dbus-proxy is required to protect the session bus: {e}"
                )));
            }
        };
        let proxy = Self { _child: child, dir };
        for _ in 0..100 {
            if proxy.socket().exists() {
                return Ok(Some(proxy));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err(TetherError::Sandbox("xdg-dbus-proxy did not start".into()))
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("bus")
    }
}

impl Drop for DbusProxy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/root"), PathBuf::from)
}

struct Args(Vec<OsString>);

impl Args {
    fn add<const N: usize>(&mut self, args: [&dyn AsRef<std::ffi::OsStr>; N]) {
        self.0
            .extend(args.iter().map(|a| a.as_ref().to_os_string()));
    }
    fn bind(&mut self, flag: &str, path: &Path, target: &Path) {
        if path.exists() {
            self.add([&flag, &path, &target]);
        }
    }
}

pub struct SandboxBuilder;

impl SandboxBuilder {
    pub fn build_command(opts: &SandboxOptions, inner: &[String]) -> Command {
        let mut cmd = Command::new("systemd-run");
        cmd.args(["--user", "--scope", "--quiet", "--collect"])
            .arg("-p")
            .arg(format!("MemoryMax={}", opts.memory_max))
            .args(["-p", "MemorySwapMax=0", "-p"])
            .arg(format!("TasksMax={}", opts.tasks_max))
            .args(["--", "bwrap"])
            .args(Self::bwrap_args(opts))
            .arg("--")
            .args(inner)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        cmd
    }

    fn bwrap_args(opts: &SandboxOptions) -> Vec<OsString> {
        let home = home_dir();
        let mut a = Args(Vec::new());
        a.add([
            &"--unshare-all",
            &"--share-net",
            &"--die-with-parent",
            &"--new-session",
        ]);
        a.add([&"--cap-drop", &"ALL", &"--clearenv"]);
        a.add([&"--ro-bind", &"/usr", &"/usr"]);
        for (target, link) in [
            ("usr/lib", "/lib"),
            ("usr/lib64", "/lib64"),
            ("usr/bin", "/bin"),
            ("usr/sbin", "/sbin"),
        ] {
            a.add([&"--symlink", &target, &link]);
        }
        for path in [
            "/etc/resolv.conf",
            "/etc/hosts",
            "/etc/nsswitch.conf",
            "/etc/passwd",
            "/etc/group",
            "/etc/localtime",
            "/etc/ssl",
            "/etc/pki",
            "/etc/crypto-policies",
            "/etc/alternatives",
        ] {
            a.bind("--ro-bind", Path::new(path), Path::new(path));
        }
        a.add([&"--proc", &"/proc", &"--dev", &"/dev", &"--tmpfs", &"/tmp"]);
        a.add([&"--tmpfs", &home]);

        let mut path = vec![home.join(".local/bin")];
        for bind in &opts.toolchain_binds {
            a.bind("--ro-bind", bind, bind);
            path.extend(toolchain_bins(bind));
            // Registry tokens live beside the toolchain; hide them.
            for secret in ["credentials", "credentials.toml"] {
                let secret = bind.join(secret);
                if secret.exists() {
                    a.add([&"--ro-bind", &"/dev/null", &secret]);
                }
            }
        }
        if let Some(git) = &opts.git_dir {
            a.bind("--ro-bind", git, git);
        }
        if let Some(agent) = &opts.agent {
            a.bind("--ro-bind", &agent.agy_bin, &home.join(".local/bin/agy"));
            bind_gemini(&mut a, &agent.gemini_dir);
            if let Some(socket) = &agent.dbus_socket {
                a.bind("--ro-bind", socket, Path::new("/tmp/tether-bus"));
                a.add([
                    &"--setenv",
                    &"DBUS_SESSION_BUS_ADDRESS",
                    &"unix:path=/tmp/tether-bus",
                ]);
            }
        }

        if let Some(cache) = &opts.npm_cache {
            a.bind("--bind", cache, &home.join(".npm"));
        }
        a.add([&"--bind", &opts.worktree_path, &"/work"]);
        // Host git trusts this file. As a mount point it cannot be replaced by a
        // directory whose config would run commands on the host.
        let git_link = opts.worktree_path.join(".git");
        a.bind("--ro-bind", &git_link, Path::new("/work/.git"));
        a.add([&"--chdir", &"/work", &"--setenv", &"HOME", &home]);

        path.extend(["/usr/bin".into(), "/bin".into()]);
        let path = std::env::join_paths(path).unwrap_or_else(|_| "/usr/bin:/bin".into());
        a.add([&"--setenv", &"PATH", &path]);
        a.add([&"--setenv", &"LANG", &"C.UTF-8"]);
        a.add([&"--setenv", &"GIT_OPTIONAL_LOCKS", &"0"]);
        a.0
    }

    /// Checks the boundaries from inside a real sandbox.
    pub async fn run_selftest(opts: &SandboxOptions) -> Result<()> {
        info!("Running sandbox selftest");
        let home = home_dir();
        let script = format!(
            r#"
            touch /work/.tether-selftest && rm /work/.tether-selftest || {{ echo "/work is not writable"; exit 1; }}
            [ -e '{home}/.ssh' ] && {{ echo "~/.ssh is visible"; exit 1; }}
            [ -e '{home}/.config' ] && {{ echo "~/.config is visible"; exit 1; }}
            touch /usr/.tether-selftest 2>/dev/null && {{ echo "/usr is writable"; exit 1; }}
            [ -S /run/user/{uid}/bus ] && {{ echo "the session bus is visible"; exit 1; }}
            [ -S /run/user/{uid}/systemd/private ] && {{ echo "systemd is reachable"; exit 1; }}
            if [ -e /work/.git ]; then
                mv /work/.git /work/.git-moved 2>/dev/null && {{ echo "/work/.git can be replaced"; exit 1; }}
            fi
            echo sandbox-ok
            "#,
            home = home.display(),
            uid = nix::unistd::getuid(),
        );
        let output = Self::build_command(opts, &["/bin/sh".into(), "-c".into(), script])
            .output()
            .await?;
        // Requiring the marker means a sandbox that fails to start is never reported as safe.
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && stdout.trim() == "sandbox-ok" {
            return Ok(());
        }
        Err(TetherError::Sandbox(format!(
            "{} {}",
            stdout.trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// The agent may write its own conversation state, but not the settings, plugins or binaries
/// that `agy` later loads outside the sandbox.
fn bind_gemini(a: &mut Args, dir: &Path) {
    a.bind("--ro-bind", dir, dir);
    let cli = dir.join("antigravity-cli");
    a.bind("--bind", &cli, &cli);
    for name in [
        "settings.json",
        "bin",
        "builtin",
        "mcp",
        "plugin_data",
        "updater",
    ] {
        let path = cli.join(name);
        a.bind("--ro-bind", &path, &path);
    }
}

fn toolchain_bins(root: &Path) -> Vec<PathBuf> {
    let mut bins = vec![root.join("bin")];
    if let Ok(versions) = std::fs::read_dir(root.join("versions/node")) {
        let mut nodes: Vec<_> = versions.flatten().map(|e| e.path().join("bin")).collect();
        nodes.sort_by_key(|path| std::cmp::Reverse(node_version(path)));
        bins.extend(nodes);
    }
    bins.retain(|path| path.is_dir());
    bins
}

fn node_version(bin: &Path) -> Vec<u32> {
    bin.parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
        .trim_start_matches('v')
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}
