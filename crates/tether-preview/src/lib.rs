//! Runs a project's dev server in the sandbox, publishes it, and takes screenshots.
use base64::Engine as _;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tether_core::config::{home, PreviewConfig, ProjectConfig};
use tether_core::error::{Result, TetherError};
use tether_core::job::Screenshot;
use tether_sandbox::{SandboxBuilder, SandboxOptions};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tracing::warn;

/// A first install over a phone hotspot can take more than ten minutes.
const INSTALL_LIMIT: Duration = Duration::from_secs(1200);
const START_LIMIT: Duration = Duration::from_secs(90);
/// Firestore documents hold at most 1 MiB, and base64 adds a third.
const MAX_SCREENSHOT_BYTES: usize = 700_000;

/// A running preview. Dropping it stops the server and the tunnel.
pub struct Preview {
    pub port: u16,
    pub local_url: String,
    pub public_url: Option<String>,
    _server: Child,
    _tunnel: Option<Child>,
}

/// Picks an install command from the lockfile when dependencies are missing.
pub fn install_command(project: &ProjectConfig, worktree: &Path) -> Option<String> {
    if let Some(cmd) = &project.install_cmd {
        return Some(cmd.clone());
    }
    if !worktree.join("package.json").exists() || worktree.join("node_modules").exists() {
        return None;
    }
    let cmd = [
        ("pnpm-lock.yaml", "pnpm install --frozen-lockfile"),
        ("yarn.lock", "yarn install --frozen-lockfile"),
        (
            "package-lock.json",
            "npm ci --no-audit --no-fund --prefer-offline",
        ),
    ]
    .into_iter()
    .find(|(lock, _)| worktree.join(lock).exists())
    .map_or("npm install --no-audit --no-fund", |(_, cmd)| cmd);
    Some(cmd.into())
}

fn shell(sandbox: &SandboxOptions, script: &str) -> Command {
    SandboxBuilder::build_command(sandbox, &["/bin/sh".into(), "-c".into(), script.into()])
}

fn tail(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    let lines: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(8)..].join("\n")
}

pub async fn install(sandbox: &SandboxOptions, command: &str) -> Result<()> {
    // Every job starts without node_modules, so keep the downloads for the next one.
    let cache = home().join(".local/share/tether/npm-cache");
    std::fs::create_dir_all(&cache)?;
    let sandbox = &SandboxOptions {
        npm_cache: Some(cache),
        ..sandbox.clone()
    };
    let output = tokio::time::timeout(INSTALL_LIMIT, shell(sandbox, command).output())
        .await
        .map_err(|_| TetherError::Timeout(INSTALL_LIMIT.as_secs()))??;
    if output.status.success() {
        return Ok(());
    }
    let text = [output.stdout, output.stderr].concat();
    Err(TetherError::Sandbox(format!(
        "{command} failed:\n{}",
        tail(&text)
    )))
}

pub async fn start(
    config: &PreviewConfig,
    sandbox: &SandboxOptions,
    dev_cmd: &str,
) -> Result<Preview> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut server = shell(sandbox, &dev_cmd.replace("{PORT}", &port.to_string()))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    // Keep reading stderr so that a chatty server never blocks on a full pipe.
    let mut stderr = server.stderr.take();
    let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = output.clone();
    let reader = tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        while let Some(pipe) = stderr.as_mut() {
            match pipe.read(&mut chunk).await {
                Ok(n) if n > 0 => {
                    let mut kept = sink.lock().unwrap();
                    kept.extend_from_slice(&chunk[..n]);
                    let extra = kept.len().saturating_sub(16_384);
                    kept.drain(..extra);
                }
                _ => break,
            }
        }
    });

    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = tokio::time::Instant::now() + START_LIMIT;
    loop {
        if let Some(status) = server.try_wait()? {
            let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
            let text = tail(&output.lock().unwrap());
            return Err(TetherError::Sandbox(format!(
                "The dev server stopped ({status}):\n{text}"
            )));
        }
        if tokio::net::TcpStream::connect(address).await.is_ok() {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            return Err(TetherError::Timeout(START_LIMIT.as_secs()));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let (tunnel, public_url) = match config.tunnel {
        true => open_tunnel(port).await,
        false => None,
    }
    .map_or((None, None), |(child, url)| (Some(child), Some(url)));
    Ok(Preview {
        port,
        local_url: format!("http://{}:{port}", lan_ip()),
        public_url,
        _server: server,
        _tunnel: tunnel,
    })
}

/// This machine's address on the local network. Connecting a UDP socket sends nothing.
fn lan_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and_then(|_| s.local_addr()))
        .map_or_else(|_| "127.0.0.1".into(), |a| a.ip().to_string())
}

fn cloudflared() -> PathBuf {
    let local = home().join(".local/bin/cloudflared");
    if local.exists() {
        local
    } else {
        "cloudflared".into()
    }
}

async fn open_tunnel(port: u16) -> Option<(Child, String)> {
    let mut child = Command::new(cloudflared())
        // The default, QUIC, often fails on phone hotspots and guest networks.
        .args(["tunnel", "--protocol", "http2"])
        .args(["--url", &format!("http://127.0.0.1:{port}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .inspect_err(|e| warn!("cloudflared did not start: {e}"))
        .ok()?;
    let mut lines = BufReader::new(child.stderr.take()?).lines();
    let find = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(url) = tunnel_url(&line) {
                return Some(url);
            }
        }
        None
    };
    let url = tokio::time::timeout(Duration::from_secs(20), find)
        .await
        .ok()
        .flatten();
    if url.is_none() {
        warn!("Cloudflare returned no preview address");
        return None;
    }
    // The address is announced seconds before it works. Opening it too early shows an error
    // that a phone may then remember, so wait for the connection and a moment for DNS.
    let connected = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains("Registered tunnel connection") {
                return true;
            }
        }
        false
    };
    if !tokio::time::timeout(Duration::from_secs(30), connected)
        .await
        .unwrap_or(false)
    {
        warn!("The Cloudflare tunnel did not connect");
        return None;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Some((child, url?))
}

fn tunnel_url(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|w| w.starts_with("https://") && w.ends_with(".trycloudflare.com"))
        .filter(|w| !w.contains("//api."))
        .map(str::to_string)
}

/// Captures a phone-sized view of each path. A failed page is skipped, not fatal.
pub async fn screenshots(chrome: &Path, port: u16, paths: &[String]) -> Vec<Screenshot> {
    let root = ["/".to_string()];
    let paths = if paths.is_empty() { &root[..] } else { paths };
    let mut shots = Vec::new();
    for path in paths.iter().take(4) {
        match screenshot(chrome, port, path).await {
            Ok(data_uri) => shots.push(Screenshot {
                label: path.clone(),
                data_uri,
            }),
            Err(e) => warn!("No screenshot of {path}: {e}"),
        }
    }
    shots
}

async fn screenshot(chrome: &Path, port: u16, path: &str) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("page.png");
    let status = Command::new(chrome)
        .args(["--headless=new", "--hide-scrollbars", "--no-first-run"])
        .args(["--window-size=412,915", "--virtual-time-budget=8000"])
        .arg(format!(
            "--user-data-dir={}",
            dir.path().join("profile").display()
        ))
        .arg(format!("--screenshot={}", file.display()))
        .arg(format!(
            "http://127.0.0.1:{port}/{}",
            path.trim_start_matches('/')
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    tokio::time::timeout(Duration::from_secs(45), status)
        .await
        .map_err(|_| TetherError::Timeout(45))??;
    let png = tokio::fs::read(&file).await?;
    if png.len() > MAX_SCREENSHOT_BYTES {
        return Err(TetherError::Validation(format!(
            "{} bytes is too large",
            png.len()
        )));
    }
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    Ok(format!("data:image/png;base64,{data}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_tunnel_address() {
        assert_eq!(
            tunnel_url("INF |  https://big-red-cat.trycloudflare.com   |").as_deref(),
            Some("https://big-red-cat.trycloudflare.com")
        );
        assert_eq!(
            tunnel_url("POST https://api.trycloudflare.com failed"),
            None
        );
    }

    #[test]
    fn install_command_follows_the_lockfile() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = ProjectConfig::at("/repo".into());
        assert_eq!(install_command(&project, dir.path()), None);
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
        let cmd = install_command(&project, dir.path()).unwrap();
        assert!(cmd.starts_with("pnpm install"));
        std::fs::create_dir(dir.path().join("node_modules")).unwrap();
        assert_eq!(install_command(&project, dir.path()), None);
        project.install_cmd = Some("make deps".into());
        assert_eq!(install_command(&project, dir.path()).unwrap(), "make deps");
    }
}
