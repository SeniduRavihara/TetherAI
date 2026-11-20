use std::net::TcpListener;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tracing::{info, warn};

pub struct PreviewSession {
    pub port: u16,
    pub preview_url: String,
    pub local_url: String,
    dev_server: Option<Child>,
    tunnel: Option<Child>,
}

impl PreviewSession {
    pub async fn shutdown(mut self) {
        info!("Shutting down preview session on port {}", self.port);
        if let Some(mut tunnel) = self.tunnel.take() {
            let _ = tunnel.kill().await;
        }
        if let Some(mut server) = self.dev_server.take() {
            let _ = server.kill().await;
        }
    }
}

pub struct PreviewManager;

impl PreviewManager {
    /// Find an available ephemeral port
    pub fn allocate_port() -> u16 {
        match TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => listener.local_addr().map(|a| a.port()).unwrap_or(4050),
            Err(_) => 4050,
        }
    }

    /// Spawns the dev server and Cloudflare tunnel
    pub async fn start(worktree_path: &Path, dev_cmd_template: &str) -> anyhow::Result<PreviewSession> {
        let port = Self::allocate_port();
        let cmd_str = dev_cmd_template.replace("{PORT}", &port.to_string());

        info!("Starting dev server on port {port}: {cmd_str}");
        let mut parts = cmd_str.split_whitespace();
        let program = parts.next().unwrap_or("sh");
        let args: Vec<&str> = parts.collect();

        // Spawn dev server in worktree
        let dev_server = Command::new(program)
            .args(&args)
            .current_dir(worktree_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        // Wait for dev server to initialize
        tokio::time::sleep(Duration::from_secs(2)).await;

        // Spawn Cloudflare Tunnel
        info!("Creating Cloudflare Quick Tunnel for http://127.0.0.1:{port}...");
        let cloudflared_bin = if Path::new("/home/senu/.local/bin/cloudflared").exists() {
            "/home/senu/.local/bin/cloudflared"
        } else {
            "cloudflared"
        };

        let mut tunnel_child = Command::new(cloudflared_bin)
            .args(["tunnel", "--url", &format!("http://127.0.0.1:{port}")])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();

        let local_url = format!("http://10.45.180.168:{port}");
        let mut preview_url = local_url.clone();
        let mut tunnel_proc = None;

        if let Ok(ref mut child) = tunnel_child {
            if let Some(stderr) = child.stderr.take() {
                let mut reader = BufReader::new(stderr).lines();
                let timeout = tokio::time::sleep(Duration::from_secs(8));
                tokio::pin!(timeout);

                loop {
                    tokio::select! {
                        line_result = reader.next_line() => {
                            match line_result {
                                Ok(Some(line)) => {
                                    if line.contains("trycloudflare.com") {
                                        if let Some(start) = line.find("https://") {
                                            let rest = &line[start..];
                                            let end = rest.find(|c: char| c.is_whitespace() || c == '|').unwrap_or(rest.len());
                                            let found_url = rest[..end].trim().to_string();
                                            info!("🌐 Cloudflare Quick Tunnel URL active: {found_url}");
                                            preview_url = found_url;
                                            break;
                                        }
                                    }
                                }
                                Ok(None) => break,
                                Err(_) => break,
                            }
                        }
                        _ = &mut timeout => {
                            warn!("Timed out waiting for trycloudflare.com URL, falling back to LAN IP {preview_url}");
                            break;
                        }
                    }
                }

                // Drain remaining output in background so cloudflared pipe buffer never blocks
                tokio::spawn(async move {
                    while let Ok(Some(_)) = reader.next_line().await {}
                });
            }
            tunnel_proc = tunnel_child.ok();
        } else {
            warn!("cloudflared not executable or failed to spawn; falling back to LAN IP {preview_url}");
        }

        Ok(PreviewSession {
            port,
            preview_url,
            local_url,
            dev_server: Some(dev_server),
            tunnel: tunnel_proc,
        })
    }
}
