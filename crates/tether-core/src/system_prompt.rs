use crate::config::{AppConfig, ProjectConfig};
use std::fs;
use std::path::Path;

pub struct SystemPromptBuilder;

impl SystemPromptBuilder {
    /// Builds a comprehensive markdown System Prompt and Workspace Rule for the agent
    pub fn build(project_id: &str, proj: &ProjectConfig, _app: &AppConfig) -> String {
        let dev_cmd_str = proj
            .dev_cmd
            .as_deref()
            .unwrap_or("No specific dev command configured (static/headless)");
        let healthcheck_str = proj
            .healthcheck_url
            .as_deref()
            .unwrap_or("http://localhost:{PORT}");

        format!(
            r#"# Tether Sandboxed Agent Guidelines & Predefined Commands

> [!IMPORTANT]
> You are operating as Tether's autonomous development agent inside a secure Fedora Linux Bubblewrap (`bwrap`) sandbox.
> Follow these predefined commands and system rules strictly.

---

## 1. Predefined Project Commands for [{project_id}]

- **Dev / Preview Server**: `{dev_cmd_str}`
- **Healthcheck URL**: `{healthcheck_str}`
- **Base Branch**: `{base_branch}`
- **Memory Allocation**: `{memory_max}`

---

## 2. Port Forwarding & Live Preview Rules

> [!CAUTION]
> **DO NOT struggle with port forwarding or networking tunnels.**
> - DO NOT attempt to run `cloudflared`, `ngrok`, `localtunnel`, `ssh -R`, `iptables`, or system network daemons.
> - DO NOT attempt background dev server daemons yourself unless asked to verify build outputs.
> 
> **How Live Preview Works:**
> Tether host daemon (`tetherd`) automatically monitors `/work`. Whenever you create or modify files, Tether host allocates an ephemeral port (`4000-4999`), spins up the configured dev server (`{dev_cmd_str}`), and generates a live Cloudflare Quick Tunnel (`*.trycloudflare.com`) and LAN URL (`http://<IP>:<PORT>`) directly for the user.

---

## 3. Session & Chat Control Protocol

- Tether preserves your conversation context across turns for **[{project_id}]** by default.
- If the user instructs to **"create a new chat"**, **"start a new chat"**, or reset the session:
  1. Acknowledge that a new chat session is being initiated.
  2. Include the exact command tag **`[ACTION:NEW_CHAT]`** in your final response.
  3. Tether will detect this tag and automatically reset the active conversation session for subsequent prompts.

---

## 4. Sandbox Environment Rules

1. **Writable Workspace**: Your current working directory is `/work`. Only `/work` and `/tmp` are writable.
2. **Host Protection**: The host root filesystem `/usr`, `/etc`, and `/home/senu` are mounted read-only. Access to `~/.ssh` is completely blocked.
3. **No Sudo**: You do not have root or sudo privileges. Run user-level toolchains (`cargo`, `npm`, `pnpm`, `python3`, `git`).
4. **Clean Git Changes**: Inspect files before editing. Ensure valid syntax and clean formatting.
"#,
            project_id = project_id,
            dev_cmd_str = dev_cmd_str,
            healthcheck_str = healthcheck_str,
            base_branch = proj.base_branch,
            memory_max = proj.memory_max,
        )
    }

    /// Injects `AGENTS.md` into the worktree so Antigravity CLI automatically loads these rules
    pub fn inject_into_worktree(
        worktree_path: &Path,
        project_id: &str,
        proj: &ProjectConfig,
        app: &AppConfig,
    ) -> std::io::Result<()> {
        let content = Self::build(project_id, proj, app);
        let agents_md = worktree_path.join("AGENTS.md");

        if agents_md.exists() {
            let existing = fs::read_to_string(&agents_md).unwrap_or_default();
            if !existing.contains("Tether Sandboxed Agent Guidelines") {
                let combined = format!("{}\n\n{}", existing, content);
                fs::write(&agents_md, combined)?;
            }
        } else {
            fs::write(&agents_md, content)?;
        }

        // Also add AGENTS.md to .git/info/exclude if not tracked, so it won't dirty git diff
        let git_exclude = worktree_path.join(".git/info/exclude");
        if let Ok(mut text) = fs::read_to_string(&git_exclude) {
            if !text.contains("AGENTS.md") {
                text.push_str("\nAGENTS.md\n");
                let _ = fs::write(&git_exclude, text);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_system_prompt_builder() {
        let proj = ProjectConfig {
            repo: PathBuf::from("/home/senu/PROJECTS/test-repo"),
            base_branch: "main".into(),
            toolchain_binds: vec![],
            install_cmd: None,
            dev_cmd: Some("npm run dev -- -p {PORT}".into()),
            healthcheck_url: Some("http://localhost:{PORT}".into()),
            screenshot_paths: vec![],
            memory_max: "4G".into(),
            timeout_min: 15,
            env_template: None,
        };
        let app = AppConfig::load_default().unwrap_or_else(|_| AppConfig {
            device: crate::config::DeviceConfig { id: "dev".into(), owner_uid: "".into() },
            firebase: crate::config::FirebaseConfig {
                project_id: "test".into(),
                service_account_key: PathBuf::from("/tmp"),
                heartbeat_secs: 30,
            },
            agy: crate::config::AgyConfig::default(),
            limits: crate::config::LimitsConfig::default(),
            sandbox: crate::config::SandboxConfig {
                backend: "bwrap".into(),
                jobs_dir: PathBuf::from("/tmp"),
                retention_hours: 24,
                network: "shared".into(),
            },
            preview: crate::config::PreviewConfig::default(),
            projects: std::collections::HashMap::new(),
        });

        let prompt = SystemPromptBuilder::build("my-project", &proj, &app);
        assert!(prompt.contains("Predefined Project Commands for [my-project]"));
        assert!(prompt.contains("npm run dev -- -p {PORT}"));
        assert!(prompt.contains("DO NOT struggle with port forwarding or networking tunnels"));
        assert!(prompt.contains("[ACTION:NEW_CHAT]"));
    }
}
