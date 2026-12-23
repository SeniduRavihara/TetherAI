use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/root"), PathBuf::from)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub id: String,
    /// Firebase user allowed to control this machine. Remote jobs are off while it is empty.
    #[serde(default)]
    pub owner_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirebaseConfig {
    pub project_id: String,
    pub service_account_key: PathBuf,
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_secs: u64,
}

fn default_heartbeat_secs() -> u64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgyConfig {
    #[serde(default = "default_agy_bin")]
    pub binary: PathBuf,
    #[serde(default)]
    pub default_model: String,
    #[serde(default = "default_effort")]
    pub default_effort: String,
    #[serde(default = "default_print_timeout")]
    pub print_timeout_min: u64,
    #[serde(default)]
    pub pinned_version: String,
}

fn default_agy_bin() -> PathBuf {
    crate::config::home().join(".local/bin/agy")
}

fn default_effort() -> String {
    "medium".into()
}

fn default_print_timeout() -> u64 {
    25
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimitsConfig {
    #[serde(default = "default_max_concurrent_jobs")]
    pub max_concurrent_jobs: usize,
    #[serde(default = "default_max_jobs_per_hour")]
    pub max_jobs_per_hour: usize,
    #[serde(default = "default_max_tokens_per_job")]
    pub max_tokens_per_job: u64,
    #[serde(default = "default_daily_token_budget")]
    pub daily_token_budget: u64,
    #[serde(default = "default_approval_expiry_hours")]
    pub approval_expiry_hours: u64,
}

fn default_max_concurrent_jobs() -> usize {
    1
}

fn default_max_jobs_per_hour() -> usize {
    10
}

fn default_max_tokens_per_job() -> u64 {
    2_000_000
}

fn default_daily_token_budget() -> u64 {
    10_000_000
}

fn default_approval_expiry_hours() -> u64 {
    6
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxConfig {
    #[serde(default = "default_sandbox_backend")]
    pub backend: String, // "bwrap"
    pub jobs_dir: PathBuf,
    #[serde(default = "default_retention_hours")]
    pub retention_hours: u64,
    #[serde(default = "default_network")]
    pub network: String, // "shared"
}

fn default_sandbox_backend() -> String {
    "bwrap".into()
}

fn default_retention_hours() -> u64 {
    24
}

fn default_network() -> String {
    "shared".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_ttl_min")]
    pub ttl_min: u64,
    #[serde(default = "default_true")]
    pub tailscale: bool,
    /// Publish previews through a temporary Cloudflare address.
    #[serde(default = "default_true")]
    pub tunnel: bool,
    #[serde(default = "default_true")]
    pub screenshots: bool,
    #[serde(default = "default_chrome_bin")]
    pub chromium_bin: PathBuf,
}

fn default_true() -> bool {
    true
}

fn default_ttl_min() -> u64 {
    30
}

fn default_chrome_bin() -> PathBuf {
    PathBuf::from("/usr/bin/google-chrome-stable")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub repo: PathBuf,
    #[serde(default = "default_base_branch")]
    pub base_branch: String,
    #[serde(default)]
    pub toolchain_binds: Vec<PathBuf>,
    #[serde(default)]
    pub install_cmd: Option<String>,
    #[serde(default)]
    pub dev_cmd: Option<String>,
    #[serde(default)]
    pub healthcheck_url: Option<String>,
    #[serde(default)]
    pub screenshot_paths: Vec<String>,
    #[serde(default = "default_memory_max")]
    pub memory_max: String,
    #[serde(default = "default_timeout_min")]
    pub timeout_min: u64,
    #[serde(default)]
    pub env_template: Option<PathBuf>,
}

fn default_base_branch() -> String {
    "main".into()
}

fn default_memory_max() -> String {
    "6G".into()
}

fn default_timeout_min() -> u64 {
    25
}

impl ProjectConfig {
    /// A project with default settings.
    pub fn at(repo: PathBuf) -> Self {
        Self {
            repo,
            base_branch: default_base_branch(),
            toolchain_binds: vec![],
            install_cmd: None,
            dev_cmd: None,
            healthcheck_url: None,
            screenshot_paths: vec![],
            memory_max: default_memory_max(),
            timeout_min: default_timeout_min(),
            env_template: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub device: DeviceConfig,
    pub firebase: FirebaseConfig,
    #[serde(default)]
    pub agy: AgyConfig,
    #[serde(default)]
    pub limits: LimitsConfig,
    pub sandbox: SandboxConfig,
    #[serde(default)]
    pub preview: PreviewConfig,
    #[serde(default)]
    pub projects: HashMap<String, ProjectConfig>,
}

impl AppConfig {
    pub fn default_path() -> PathBuf {
        home().join(".config/tether/config.toml")
    }

    pub fn load(path: &std::path::Path) -> Result<Self, crate::error::TetherError> {
        use crate::error::TetherError::Config;
        let text = std::fs::read_to_string(path)
            .map_err(|e| Config(format!("Cannot read {}: {e}", path.display())))?;
        toml::from_str(&text).map_err(|e| Config(format!("Invalid {}: {e}", path.display())))
    }

    pub fn load_default() -> Result<Self, crate::error::TetherError> {
        Self::load(&Self::default_path())
    }

    /// Project names without the second spelling of the same repository ("a-lk" and "a.lk").
    pub fn project_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .projects
            .keys()
            .filter(|name| {
                let dotted = name.replace('-', ".");
                dotted == **name
                    || self
                        .projects
                        .get(&dotted)
                        .is_none_or(|p| p.repo != self.projects[*name].repo)
            })
            .cloned()
            .collect();
        names.sort();
        names
    }

    pub fn get_project(&self, name: &str) -> Option<&ProjectConfig> {
        if let Some(p) = self.projects.get(name) {
            return Some(p);
        }
        let dashed = name.replace('.', "-");
        if let Some(p) = self.projects.get(&dashed) {
            return Some(p);
        }
        let dotted = name.replace('-', ".");
        if let Some(p) = self.projects.get(&dotted) {
            return Some(p);
        }
        None
    }
}

impl Default for AgyConfig {
    fn default() -> Self {
        Self {
            binary: default_agy_bin(),
            default_model: String::new(),
            default_effort: default_effort(),
            print_timeout_min: default_print_timeout(),
            pinned_version: String::new(),
        }
    }
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_concurrent_jobs: default_max_concurrent_jobs(),
            max_jobs_per_hour: default_max_jobs_per_hour(),
            max_tokens_per_job: default_max_tokens_per_job(),
            daily_token_budget: default_daily_token_budget(),
            approval_expiry_hours: default_approval_expiry_hours(),
        }
    }
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ttl_min: default_ttl_min(),
            tailscale: true,
            tunnel: true,
            screenshots: true,
            chromium_bin: default_chrome_bin(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_spellings_of_a_project_are_listed_once() {
        let config: AppConfig = toml::from_str(
            r#"
            [device]
            id = "laptop"
            [firebase]
            project_id = "p"
            service_account_key = "/k"
            [sandbox]
            jobs_dir = "/tmp/jobs"
            [projects.test-repo]
            repo = "/a"
            [projects.shop-lk]
            repo = "/b"
            [projects."shop.lk"]
            repo = "/b"
            "#,
        )
        .unwrap();
        assert_eq!(config.project_names(), ["shop.lk", "test-repo"]);
        assert!(config.device.owner_uid.is_empty());
        assert!(config.get_project("shop-lk").is_some());
    }

    #[test]
    fn test_app_config_defaults() {
        let agy = AgyConfig::default();
        assert_eq!(agy.default_effort, "medium");
        assert_eq!(agy.print_timeout_min, 25);

        let limits = LimitsConfig::default();
        assert_eq!(limits.max_concurrent_jobs, 1);
        assert_eq!(limits.max_jobs_per_hour, 10);
        assert_eq!(limits.max_tokens_per_job, 2_000_000);

        let preview = PreviewConfig::default();
        assert!(preview.enabled);
        assert!(preview.tailscale);
        assert_eq!(preview.ttl_min, 30);
    }
}
