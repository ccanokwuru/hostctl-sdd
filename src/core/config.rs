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
use crate::core::fs::{read_file_string, write_atomic};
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

    let content = serde_json::to_vec_pretty(config).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize host.json: {}", e))
    })?;

    write_atomic(&host_config_path(root), &content)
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
