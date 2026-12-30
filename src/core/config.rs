//! Host-level configuration management (`@config/host.json`).
//!
//! Implements `HOSTCTL_ROOT` resolution (SPEC-01.R1) and `host.json`
//! load/save with validation (SPEC-01.R3, SPEC-01.R4). Manifest models live in
//! [`crate::manifest`] and are re-exported here for compatibility.

use std::path::{Path, PathBuf};

use ipnet::IpNet;
use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{read_file_string, write_secret};
use crate::runtime::RuntimeConfig;

pub use crate::manifest::*;

/// Default HOSTCTL_ROOT path.
const DEFAULT_HOSTCTL_ROOT: &str = "/opt/host";

/// Host config file relative path.
const HOST_CONFIG_FILE: &str = "@config/host.json";

/// Config schema version.
const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Email validation regex (matches host.schema.json format email intent).
const EMAIL_REGEX: &str = r"^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$";

/// Listen address regex (127.0.0.1:port).
const LISTEN_REGEX: &str = r"^127\.0\.0\.1:[1-9][0-9]{0,4}$";

/// Public exposure domain regex (matches host.schema.json).
const PUBLIC_DOMAIN_REGEX: &str = r"^[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$";

lazy_static! {
    static ref EMAIL_RE: Regex = Regex::new(EMAIL_REGEX).unwrap();
    static ref LISTEN_RE: Regex = Regex::new(LISTEN_REGEX).unwrap();
    static ref PUBLIC_DOMAIN_RE: Regex = Regex::new(PUBLIC_DOMAIN_REGEX).unwrap();
}

/// Main host configuration (`@config/host.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostConfig {
    /// Schema version.
    pub schema_version: u32,

    /// ACME email for Let's Encrypt certificates.
    pub acme_email: String,

    /// Use ACME staging environment.
    #[serde(default)]
    pub acme_staging: bool,

    /// Caddy Docker image.
    #[serde(default = "default_caddy_image")]
    pub caddy_image: String,

    /// Caddy memory limit (e.g. "64m").
    #[serde(default = "default_caddy_memory_limit")]
    pub caddy_memory_limit: String,

    /// OCI container runtime backend selection (Podman default, Docker optional).
    #[serde(default)]
    pub runtime: RuntimeConfig,

    /// Number of releases to keep per app.
    #[serde(default = "default_release_retention")]
    pub release_retention: u32,

    /// Number of static releases to keep.
    #[serde(default = "default_static_retention")]
    pub static_retention: u32,

    /// Maximum upload size in MB.
    #[serde(default = "default_max_upload_mb")]
    pub max_upload_mb: u32,

    /// Optional global database backup overrides (SPEC-06.R9/R10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<HostBackupConfig>,

    /// Web UI configuration.
    #[serde(default)]
    pub ui: UiConfig,

    /// Deployment/CI and VPS bootstrap environment settings.
    #[serde(default)]
    pub setup: SetupConfig,
}

/// Deployment/CI and VPS bootstrap environment settings stored in `host.json`.
///
/// Maps to the `.env.example` variables: `HOSTCTL_PANEL_URL`,
/// `HOSTCTL_DEPLOY_TOKEN`, `HOSTCTL_SSH_HOST`, `HOSTCTL_SSH_USER`,
/// `HOSTCTL_SSH_KEY`, `HOSTCTL_USER`, `HOSTCTL_ROOT`, `HOSTCTL_RUNTIME`,
/// `VERSION`, and `RUST_LOG` (`EMAIL` maps to `acmeEmail`).
/// `deployToken` and `sshKey` are secrets and are never rendered in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupConfig {
    #[serde(default)]
    pub panel_url: String,
    #[serde(default)]
    pub deploy_token: String,
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default = "default_setup_user")]
    pub ssh_user: String,
    #[serde(default)]
    pub ssh_key: String,
    #[serde(default = "default_setup_user")]
    pub hostctl_user: String,
    #[serde(default = "default_setup_root")]
    pub hostctl_root: String,
    #[serde(default = "default_setup_version")]
    pub version: String,
    #[serde(default = "default_setup_rust_log")]
    pub rust_log: String,
}

fn default_setup_user() -> String {
    "deploy".to_string()
}

fn default_setup_root() -> String {
    "/opt/host".to_string()
}

fn default_setup_version() -> String {
    "latest".to_string()
}

fn default_setup_rust_log() -> String {
    "hostctl=info".to_string()
}

impl Default for SetupConfig {
    fn default() -> Self {
        Self {
            panel_url: String::new(),
            deploy_token: String::new(),
            ssh_host: String::new(),
            ssh_user: default_setup_user(),
            ssh_key: String::new(),
            hostctl_user: default_setup_user(),
            hostctl_root: default_setup_root(),
            version: default_setup_version(),
            rust_log: default_setup_rust_log(),
        }
    }
}

impl SetupConfig {
    /// Validate setup fields (1:1 with `schemas/host.schema.json`).
    pub fn validate(&self) -> Result<()> {
        if self.panel_url.len() > 512 {
            return Err(HostctlError::validation(
                "setup.panelUrl must be at most 512 characters".to_string(),
            ));
        }
        if !self.panel_url.is_empty() {
            let parsed = url::Url::parse(&self.panel_url).map_err(|_| {
                HostctlError::validation(format!(
                    "Invalid setup.panelUrl '{}' (expected http(s):// URL)",
                    self.panel_url
                ))
            })?;
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                return Err(HostctlError::validation(format!(
                    "Invalid setup.panelUrl '{}' (expected http(s):// URL)",
                    self.panel_url
                )));
            }
        }
        if self.deploy_token.len() > 512 {
            return Err(HostctlError::validation(
                "setup.deployToken must be at most 512 characters".to_string(),
            ));
        }
        if !self.deploy_token.is_empty()
            && crate::security::tokens::parse_token(&self.deploy_token).is_none()
        {
            return Err(HostctlError::validation(
                "setup.deployToken must match hctl_<24-char-id>_<secret>".to_string(),
            ));
        }
        if self.ssh_host.len() > 255
            || self
                .ssh_host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(HostctlError::validation(
                "Invalid setup.sshHost (max 255 chars, no whitespace)".to_string(),
            ));
        }
        validate_setup_user("setup.sshUser", &self.ssh_user)?;
        validate_setup_user("setup.hostctlUser", &self.hostctl_user)?;
        if self.ssh_key.len() > 16_384 {
            return Err(HostctlError::validation(
                "setup.sshKey must be at most 16384 characters".to_string(),
            ));
        }
        if !self.ssh_key.is_empty()
            && !(self.ssh_key.trim_start().starts_with("-----BEGIN ")
                && self.ssh_key.contains("PRIVATE KEY-----"))
        {
            return Err(HostctlError::validation(
                "setup.sshKey must be a PEM/OpenSSH private key".to_string(),
            ));
        }
        if self.hostctl_root.len() > 255
            || self.hostctl_root.contains("..")
            || !self
                .hostctl_root
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        {
            return Err(HostctlError::validation(
                "setup.hostctlRoot must be an absolute path within allowed characters".to_string(),
            ));
        }
        if !self.hostctl_root.starts_with('/') {
            return Err(HostctlError::validation(
                "setup.hostctlRoot must be an absolute path".to_string(),
            ));
        }
        if self.version.len() > 64
            || !self
                .version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        {
            return Err(HostctlError::validation(
                "Invalid setup.version (use 'latest' or a git tag)".to_string(),
            ));
        }
        if self.rust_log.len() > 256 || self.rust_log.chars().any(|c| c.is_control()) {
            return Err(HostctlError::validation(
                "Invalid setup.rustLog (max 256 chars, single line)".to_string(),
            ));
        }
        Ok(())
    }
}

fn validate_setup_user(label: &str, value: &str) -> Result<()> {
    let valid = value.len() <= 32
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| {
                if i == 0 {
                    b.is_ascii_lowercase() || b == b'_'
                } else {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                }
            });
    if !valid {
        return Err(HostctlError::validation(format!(
            "Invalid {} '{}' (allowed: a-z 0-9 _ -, max 32 chars, must start with a-z or _)",
            label, value
        )));
    }
    Ok(())
}

/// Optional host-level backup overrides applied on top of engine manifests.
///
/// All fields are optional so `@config/host.json` may configure only
/// `retentionDays` or only `externalHook`. The executable referenced by
/// `externalHook` must be an absolute path outside `@statics/*` and
/// `@web-services/*` (SPEC-06.R9, CONST-09).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBackupConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_hook: Option<String>,
}

fn default_caddy_image() -> String {
    "docker.io/library/caddy:2-alpine".to_string()
}

fn default_caddy_memory_limit() -> String {
    "64m".to_string()
}

fn default_release_retention() -> u32 {
    5
}

fn default_static_retention() -> u32 {
    5
}

fn default_max_upload_mb() -> u32 {
    50
}

/// Web UI configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiConfig {
    /// Enable Web UI.
    pub enabled: bool,

    /// Listen address (must be 127.0.0.1:port per SPEC-01.R4).
    pub listen: String,

    /// Idle timeout in seconds.
    #[serde(default = "default_ui_idle_timeout")]
    pub idle_timeout_secs: u32,

    /// Session TTL in seconds.
    #[serde(default = "default_ui_session_ttl")]
    pub session_ttl_secs: u32,

    /// Public exposure configuration.
    #[serde(default)]
    pub public_exposure: PublicExposureConfig,
}

fn default_ui_idle_timeout() -> u32 {
    600
}

fn default_ui_session_ttl() -> u32 {
    43_200
}

/// Public exposure configuration for Web UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicExposureConfig {
    /// Enable public exposure via Caddy.
    pub enabled: bool,

    /// Domain for public access.
    #[serde(default)]
    pub domain: Option<String>,

    /// Allowed CIDRs (empty = all).
    #[serde(default)]
    pub allowed_cidrs: Vec<String>,
}

impl Default for PublicExposureConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            domain: None,
            allowed_cidrs: Vec::new(),
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            listen: "127.0.0.1:9090".to_string(),
            idle_timeout_secs: default_ui_idle_timeout(),
            session_ttl_secs: default_ui_session_ttl(),
            public_exposure: PublicExposureConfig::default(),
        }
    }
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            acme_email: "admin@example.com".to_string(),
            acme_staging: false,
            caddy_image: default_caddy_image(),
            caddy_memory_limit: default_caddy_memory_limit(),
            runtime: RuntimeConfig::default(),
            release_retention: default_release_retention(),
            static_retention: default_static_retention(),
            max_upload_mb: default_max_upload_mb(),
            backup: None,
            ui: UiConfig::default(),
            setup: SetupConfig::default(),
        }
    }
}

impl HostConfig {
    /// Validate the configuration.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.schema_version, CONFIG_SCHEMA_VERSION
            )));
        }

        if self.acme_email.len() < 3
            || self.acme_email.len() > 254
            || !EMAIL_RE.is_match(&self.acme_email)
        {
            return Err(HostctlError::validation(format!(
                "Invalid ACME email: {}",
                self.acme_email
            )));
        }

        if self.caddy_image.is_empty() {
            return Err(HostctlError::validation(
                "caddyImage must not be empty".to_string(),
            ));
        }

        if !(1..=50).contains(&self.release_retention) {
            return Err(HostctlError::validation(
                "releaseRetention must be between 1 and 50".to_string(),
            ));
        }
        if !(1..=50).contains(&self.static_retention) {
            return Err(HostctlError::validation(
                "staticRetention must be between 1 and 50".to_string(),
            ));
        }
        if !(1..=512).contains(&self.max_upload_mb) {
            return Err(HostctlError::validation(
                "maxUploadMb must be between 1 and 512".to_string(),
            ));
        }

        validate_memory_limit(&self.caddy_memory_limit)?;

        if let Some(binary) = &self.runtime.binary {
            if binary.trim().is_empty() {
                return Err(HostctlError::validation(
                    "runtime.binary must not be empty".to_string(),
                ));
            }
            if !binary
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-'))
            {
                return Err(HostctlError::validation(format!(
                    "runtime.binary contains invalid characters: {}",
                    binary
                )));
            }
        }
        if let Some(backup) = &self.backup {
            if let Some(days) = backup.retention_days {
                if !(1..=365).contains(&days) {
                    return Err(HostctlError::validation(
                        "backup.retentionDays must be between 1 and 365".to_string(),
                    ));
                }
            }
            if let Some(cron) = &backup.schedule_cron {
                if cron.split_whitespace().count() != 5 {
                    return Err(HostctlError::validation(format!(
                        "backup.scheduleCron '{}' must contain 5 fields",
                        cron
                    )));
                }
            }
            if let Some(hook) = &backup.external_hook {
                if hook.trim().is_empty() {
                    return Err(HostctlError::validation(
                        "backup.externalHook must not be empty".to_string(),
                    ));
                }
            }
        }
        self.ui.validate()?;
        self.setup.validate()?;

        Ok(())
    }

    /// Create a default configuration with the given ACME email.
    pub fn with_email(email: String) -> Self {
        let mut config = Self::default();
        config.acme_email = email;
        config
    }
}

impl UiConfig {
    pub fn validate(&self) -> Result<()> {
        if !LISTEN_RE.is_match(&self.listen) {
            return Err(HostctlError::validation(format!(
                "UI listen must be 127.0.0.1:port, got: {}",
                self.listen
            )));
        }

        if self.idle_timeout_secs > 86_400 {
            return Err(HostctlError::validation(
                "idleTimeoutSecs must be <= 86400 (24h)".to_string(),
            ));
        }

        if !(300..=604_800).contains(&self.session_ttl_secs) {
            return Err(HostctlError::validation(
                "sessionTtlSecs must be between 300 (5min) and 604800 (7days)".to_string(),
            ));
        }

        if let Some(domain) = &self.public_exposure.domain {
            if !PUBLIC_DOMAIN_RE.is_match(domain) {
                return Err(HostctlError::validation(format!(
                    "Invalid domain for public exposure: {}",
                    domain
                )));
            }
        }

        if self.public_exposure.enabled && self.public_exposure.domain.is_none() {
            return Err(HostctlError::validation(
                "Domain required when public exposure is enabled".to_string(),
            ));
        }

        for cidr in &self.public_exposure.allowed_cidrs {
            if cidr.len() < 3 || cidr.len() > 64 || cidr.parse::<IpNet>().is_err() {
                return Err(HostctlError::validation(format!(
                    "Invalid CIDR: {}",
                    cidr
                )));
            }
        }

        Ok(())
    }
}

/// Resolve HOSTCTL_ROOT per SPEC-01.R1 priority:
/// 1. CLI flag `--root <path>`
/// 2. Environment variable `HOSTCTL_ROOT`
/// 3. Default `/opt/host`
pub fn resolve_hostctl_root(cli_root: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = cli_root {
        return Ok(path.to_path_buf());
    }

    if let Ok(env_root) = std::env::var("HOSTCTL_ROOT") {
        if !env_root.is_empty() {
            return Ok(PathBuf::from(env_root));
        }
    }

    Ok(PathBuf::from(DEFAULT_HOSTCTL_ROOT))
}

/// Get the host config file path.
pub fn host_config_path(root: &Path) -> PathBuf {
    root.join(HOST_CONFIG_FILE)
}

/// Load host configuration from file.
pub fn load_host_config(root: &Path) -> Result<HostConfig> {
    let config_path = host_config_path(root);

    if !config_path.exists() {
        return Err(HostctlError::not_found(format!(
            "Host config not found at {} (run 'hostctl init')",
            config_path.display()
        )));
    }

    let content = read_file_string(root, Path::new(HOST_CONFIG_FILE))?;
    let config: HostConfig = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!("Failed to parse host.json: {}", e))
    })?;

    config.validate()?;
    Ok(config)
}

/// Save host configuration to file (atomic write).
pub fn save_host_config(root: &Path, config: &HostConfig) -> Result<()> {
    config.validate()?;

    let mut content = serde_json::to_vec_pretty(config).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize host.json: {}", e))
    })?;
    content.push(b'\n');

    // host.json can contain deployment/CI setup secrets (SPEC-09.R12).
    write_secret(&host_config_path(root), &content)
}

/// Ensure host config exists, creating default if needed.
pub fn ensure_host_config(root: &Path, email: Option<String>) -> Result<HostConfig> {
    let config_path = host_config_path(root);

    if config_path.exists() {
        return load_host_config(root);
    }

    let config = match email {
        Some(e) => HostConfig::with_email(e),
        None => HostConfig::default(),
    };

    save_host_config(root, &config)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimeKind;
    use tempfile::TempDir;

    #[test]
    fn test_resolve_hostctl_root() {
        let root = resolve_hostctl_root(Some(Path::new("/custom/path"))).unwrap();
        assert_eq!(root, PathBuf::from("/custom/path"));
    }

    #[test]
    fn test_default_host_config() {
        let config = HostConfig::default();
        assert!(config.validate().is_ok());
        assert_eq!(config.max_upload_mb, 50);
        assert_eq!(config.ui.session_ttl_secs, 43_200);
    }

    #[test]
    fn test_host_config_validation() {
        let mut config = HostConfig::default();

        config.acme_email = "invalid".to_string();
        assert!(config.validate().is_err());

        config.acme_email = "test@example.com".to_string();
        config.release_retention = 0;
        assert!(config.validate().is_err());
        config.release_retention = 51;
        assert!(config.validate().is_err());
        config.release_retention = 5;

        config.max_upload_mb = 0;
        assert!(config.validate().is_err());
        config.max_upload_mb = 513;
        assert!(config.validate().is_err());
        config.max_upload_mb = 50;

        config.caddy_memory_limit = "invalid".to_string();
        assert!(config.validate().is_err());
        config.caddy_memory_limit = "64m".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_ui_config_validation() {
        let mut ui = UiConfig::default();

        ui.listen = "0.0.0.0:9090".to_string();
        assert!(ui.validate().is_err());
        ui.listen = "127.0.0.1:9090".to_string();
        assert!(ui.validate().is_ok());

        ui.public_exposure.enabled = true;
        ui.public_exposure.domain = None;
        assert!(ui.validate().is_err());
        ui.public_exposure.domain = Some("panel.example.com".to_string());
        assert!(ui.validate().is_ok());

        ui.public_exposure.domain = Some("not-a-domain".to_string());
        assert!(ui.validate().is_err());
        ui.public_exposure.domain = Some("panel.example.com".to_string());

        ui.public_exposure.allowed_cidrs = vec!["999.0.0.0/8".to_string()];
        assert!(ui.validate().is_err());
        ui.public_exposure.allowed_cidrs = vec!["10.0.0.0/8".to_string()];
        assert!(ui.validate().is_ok());

        ui.session_ttl_secs = 299;
        assert!(ui.validate().is_err());
        ui.session_ttl_secs = 604_801;
        assert!(ui.validate().is_err());
    }

    #[test]
    fn test_setup_defaults_validate_and_schema_parity() {
        let setup = SetupConfig::default();
        setup.validate().unwrap();
        assert_eq!(setup.ssh_user, "deploy");
        assert_eq!(setup.hostctl_user, "deploy");
        assert_eq!(setup.hostctl_root, "/opt/host");
        assert_eq!(setup.version, "latest");
        assert_eq!(setup.rust_log, "hostctl=info");

        let mut config = HostConfig::default();
        config.setup.panel_url = "https://panel.example.com".to_string();
        config.setup.ssh_host = "203.0.113.10".to_string();
        config.validate().unwrap();

        config.setup.panel_url = "ftp://bad".to_string();
        assert!(config.validate().is_err());
        config.setup.panel_url = String::new();

        config.setup.deploy_token = "not-a-token".to_string();
        assert!(config.validate().is_err());
        config.setup.deploy_token = "hctl_abcdefghijklmnopqrstuvwx_secret".to_string();
        config.validate().unwrap();

        config.setup.ssh_key = "not a key".to_string();
        assert!(config.validate().is_err());
        config.setup.ssh_key = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----".to_string();
        config.validate().unwrap();

        config.setup.hostctl_root = "relative/path".to_string();
        assert!(config.validate().is_err());
        config.setup.hostctl_root = "/opt/../etc".to_string();
        assert!(config.validate().is_err());
        config.setup.hostctl_root = "/opt/host".to_string();

        config.setup.ssh_user = "Bad User".to_string();
        assert!(config.validate().is_err());
        config.setup.ssh_user = "deploy".to_string();
        config.validate().unwrap();
    }

    #[test]
    fn test_old_host_json_without_setup_loads_via_defaults() {
        let json = r#"{"schemaVersion":1,"acmeEmail":"a@b.co"}"#;
        let config: HostConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.setup, SetupConfig::default());
        config.validate().unwrap();
    }

    #[test]
    fn test_host_config_rejects_unknown_fields() {
        let json = r#"{"schemaVersion":1,"acmeEmail":"a@b.co","bogus":true}"#;
        assert!(serde_json::from_str::<HostConfig>(json).is_err());
    }

    #[test]
    fn test_runtime_config_defaults_and_validation() {
        let config = HostConfig::default();
        assert_eq!(config.runtime.kind, RuntimeKind::Podman);
        assert_eq!(config.runtime.resolve().binary(), "podman");

        let mut docker_cfg = HostConfig::default();
        docker_cfg.runtime.kind = RuntimeKind::Docker;
        assert_eq!(docker_cfg.runtime.resolve().binary(), "docker");
        assert!(docker_cfg.validate().is_ok());

        docker_cfg.runtime.binary = Some("/usr/local/bin/docker".to_string());
        assert_eq!(docker_cfg.runtime.resolve().binary(), "/usr/local/bin/docker");
        assert!(docker_cfg.validate().is_ok());

        docker_cfg.runtime.binary = Some("/usr/bin/podman --rootless".to_string());
        assert!(docker_cfg.validate().is_err());
    }

    #[test]
    fn test_load_save_host_config() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("@config")).unwrap();

        let config = HostConfig::with_email("test@example.com".to_string());
        save_host_config(root, &config).unwrap();

        let loaded = load_host_config(root).unwrap();
        assert_eq!(loaded.acme_email, "test@example.com");
    }
}
