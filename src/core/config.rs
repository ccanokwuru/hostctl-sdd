//! Configuration management for hostctl
//!
//! Implements HOSTCTL_ROOT resolution (SPEC-01.R1) and host.json
//! load/save with validation (SPEC-01.R3, SPEC-01.R4).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{read_file_string, write_atomic, write_secret, validate_path_within_root};
use directories::ProjectDirs;
use ipnet::IpNet;
use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

/// Default HOSTCTL_ROOT path
const DEFAULT_HOSTCTL_ROOT: &str = "/opt/host";

/// Host config file name
const HOST_CONFIG_FILE: &str = "@config/host.json";

/// Config schema version
const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Email validation regex
const EMAIL_REGEX: &str = r"^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$";

/// Memory limit regex (e.g., "64m", "1g")
const MEMORY_LIMIT_REGEX: &str = r"^[1-9][0-9]*[mg]$";

/// Listen address regex (127.0.0.1:port)
const LISTEN_REGEX: &str = r"^127\.0\.0\.1:[1-9][0-9]{0,4}$";

/// Domain regex for validation (matches web-service.schema.json)
const FQDN_REGEX: &str = r"^(\*\.)?[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)+$";

/// Database name regex (matches web-service.schema.json)
const DB_NAME_REGEX: &str = r"^[a-z][a-z0-9_]{0,62}$";

lazy_static::lazy_static! {
    static ref EMAIL_RE: Regex = Regex::new(EMAIL_REGEX).unwrap();
    static ref MEMORY_LIMIT_RE: Regex = Regex::new(MEMORY_LIMIT_REGEX).unwrap();
    static ref LISTEN_RE: Regex = Regex::new(LISTEN_REGEX).unwrap();
    static ref FQDN_RE: Regex = Regex::new(FQDN_REGEX).unwrap();
    static ref DB_NAME_RE: Regex = Regex::new(DB_NAME_REGEX).unwrap();
}

/// Validate a domain name, enforcing both the pattern and the 253-char limit.
fn is_valid_domain(domain: &str) -> bool {
    domain.len() <= 253 && FQDN_RE.is_match(domain)
}

/// Main host configuration (host.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfig {
    /// Schema version for migration
    pub schema_version: u32,

    /// ACME email for Let's Encrypt certificates
    pub acme_email: String,

    /// Use ACME staging environment
    #[serde(default)]
    pub acme_staging: bool,

    /// Caddy Docker image
    #[serde(default = "default_caddy_image")]
    pub caddy_image: String,

    /// Caddy memory limit (e.g., "64m")
    #[serde(default = "default_caddy_memory_limit")]
    pub caddy_memory_limit: String,

    /// Number of releases to keep per app
    #[serde(default = "default_release_retention")]
    pub release_retention: u32,

    /// Number of static releases to keep
    #[serde(default = "default_static_retention")]
    pub static_retention: u32,

    /// Maximum upload size in MB
    #[serde(default = "default_max_upload_mb")]
    pub max_upload_mb: u32,

    /// Web UI configuration
    #[serde(default)]
    pub ui: UiConfig,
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
    64
}

/// Web UI configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiConfig {
    /// Enable Web UI
    #[serde(default = "default_ui_enabled")]
    pub enabled: bool,

    /// Listen address (must be 127.0.0.1:port per SPEC-01.R4)
    #[serde(default = "default_ui_listen")]
    pub listen: String,

    /// Idle timeout in seconds (0 = disabled)
    #[serde(default = "default_ui_idle_timeout")]
    pub idle_timeout_secs: u32,

    /// Session TTL in seconds
    #[serde(default = "default_ui_session_ttl")]
    pub session_ttl_secs: u32,

    /// Public exposure configuration
    #[serde(default)]
    pub public_exposure: PublicExposureConfig,
}

fn default_ui_enabled() -> bool {
    true
}

fn default_ui_listen() -> String {
    "127.0.0.1:9090".to_string()
}

fn default_ui_idle_timeout() -> u32 {
    600
}

fn default_ui_session_ttl() -> u32 {
    86400 // 24 hours
}

/// Public exposure configuration for Web UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicExposureConfig {
    /// Enable public exposure via Caddy
    #[serde(default)]
    pub enabled: bool,

    /// Domain for public access
    #[serde(default)]
    pub domain: Option<String>,

    /// Allowed CIDRs (empty = all)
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
            idle_timeout_secs: 600,
            session_ttl_secs: 86400,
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
            release_retention: default_release_retention(),
            static_retention: default_static_retention(),
            max_upload_mb: default_max_upload_mb(),
            ui: UiConfig::default(),
        }
    }
}

impl HostConfig {
    /// Validate the configuration
    pub fn validate(&self) -> Result<()> {
        // Schema version
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(HostctlError::config_error(format!(
                "Unsupported schema version: {} (expected {})",
                self.schema_version, CONFIG_SCHEMA_VERSION
            )));
        }

        // ACME email
        if !EMAIL_RE.is_match(&self.acme_email) {
            return Err(HostctlError::config_error(format!(
                "Invalid ACME email: {}",
                self.acme_email
            )));
        }

        // Retention values (1..=50)
        if !(1..=50).contains(&self.release_retention) {
            return Err(HostctlError::config_error(
                "releaseRetention must be between 1 and 50".to_string(),
            ));
        }
        if !(1..=50).contains(&self.static_retention) {
            return Err(HostctlError::config_error(
                "staticRetention must be between 1 and 50".to_string(),
            ));
        }

        // Max upload (1..=512)
        if !(1..=512).contains(&self.max_upload_mb) {
            return Err(HostctlError::config_error(
                "maxUploadMb must be between 1 and 512".to_string(),
            ));
        }

        // Caddy memory limit
        if !MEMORY_LIMIT_RE.is_match(&self.caddy_memory_limit) {
            return Err(HostctlError::config_error(format!(
                "Invalid caddyMemoryLimit format: {} (expected e.g., '64m' or '1g')",
                self.caddy_memory_limit
            )));
        }

        // UI config
        self.ui.validate()?;

        Ok(())
    }

    /// Create a default configuration with the given ACME email
    pub fn with_email(email: String) -> Self {
        let mut config = Self::default();
        config.acme_email = email;
        config
    }
}

impl UiConfig {
    pub fn validate(&self) -> Result<()> {
        // Listen address must be 127.0.0.1:port
        if !LISTEN_RE.is_match(&self.listen) {
            return Err(HostctlError::config_error(format!(
                "UI listen must be 127.0.0.1:port, got: {}",
                self.listen
            )));
        }

        // Idle timeout (0..=86400)
        if self.idle_timeout_secs > 86400 {
            return Err(HostctlError::config_error(
                "idleTimeoutSecs must be <= 86400 (24h)".to_string(),
            ));
        }

        // Session TTL (300..=604800)
        if !(300..=604800).contains(&self.session_ttl_secs) {
            return Err(HostctlError::config_error(
                "sessionTtlSecs must be between 300 (5min) and 604800 (7days)".to_string(),
            ));
        }

        // Public exposure
        if self.public_exposure.enabled {
            if let Some(domain) = &self.public_exposure.domain {
                if !is_valid_domain(domain) {
                    return Err(HostctlError::config_error(format!(
                        "Invalid domain for public exposure: {}",
                        domain
                    )));
                }
            } else {
                return Err(HostctlError::config_error(
                    "Domain required when public exposure is enabled".to_string(),
                ));
            }

            // Validate CIDRs if provided
            for cidr in &self.public_exposure.allowed_cidrs {
                if cidr.parse::<ipnet::IpNet>().is_err() {
                    return Err(HostctlError::config_error(format!(
                        "Invalid CIDR: {}",
                        cidr
                    )));
                }
            }
        }

        Ok(())
    }
}

/// Resolve HOSTCTL_ROOT per SPEC-01.R1 priority:
/// 1. CLI flag --root <path>
/// 2. Environment variable HOSTCTL_ROOT
/// 3. Default /opt/host
pub fn resolve_hostctl_root(cli_root: Option<&Path>) -> Result<PathBuf> {
    // 1. CLI flag
    if let Some(path) = cli_root {
        return Ok(path.to_path_buf());
    }

    // 2. Environment variable
    if let Ok(env_root) = std::env::var("HOSTCTL_ROOT") {
        return Ok(PathBuf::from(env_root));
    }

    // 3. Default
    Ok(PathBuf::from(DEFAULT_HOSTCTL_ROOT))
}

/// Get the host config file path
pub fn host_config_path(root: &Path) -> PathBuf {
    root.join(HOST_CONFIG_FILE)
}

/// Load host configuration from file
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
        HostctlError::config_error(format!("Failed to parse host.json: {}", e))
    })?;

    config.validate()?;
    Ok(config)
}

/// Save host configuration to file (atomic write)
pub fn save_host_config(root: &Path, config: &HostConfig) -> Result<()> {
    config.validate()?;

    let content = serde_json::to_vec_pretty(config).map_err(|e| {
        HostctlError::config_error(format!("Failed to serialize host.json: {}", e))
    })?;

    write_atomic(&host_config_path(root), &content)
}

/// Ensure host config exists, creating default if needed
pub fn ensure_host_config(root: &Path, email: Option<String>) -> Result<HostConfig> {
    let config_path = host_config_path(root);

    if config_path.exists() {
        return load_host_config(root);
    }

    // Create default config
    let config = match email {
        Some(e) => HostConfig::with_email(e),
        None => HostConfig::default(),
    };

    save_host_config(root, &config)?;
    Ok(config)
}

/// Configuration for a specific app (static or service)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    /// Schema version
    pub schema_version: u32,

    /// App name (DNS-safe slug)
    pub name: String,

    /// App type
    #[serde(rename = "type")]
    pub app_type: AppType,

    /// Whether the app is enabled
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// App type discriminant
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppType {
    Static,
    Service,
    Database,
}

/// Static app manifest (app.json in @statics/<name>/)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticAppManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Domains to serve (at least 1)
    pub domains: Vec<String>,

    /// WWW redirect behavior
    #[serde(default = "default_www_redirect")]
    pub www_redirect: WwwRedirect,

    /// Root directory within release
    #[serde(default = "default_root")]
    pub root: String,

    /// Index file
    #[serde(default = "default_index")]
    pub index: String,

    /// SPA mode (fallback to index.html)
    #[serde(default)]
    pub spa: bool,

    /// Enable compression
    #[serde(default = "default_true")]
    pub compression: bool,

    /// Custom headers
    #[serde(default)]
    pub headers: HashMap<String, String>,

    /// Subpath routing to services
    #[serde(default)]
    pub subpaths: Vec<SubpathConfig>,
}

fn default_www_redirect() -> WwwRedirect {
    WwwRedirect::None
}

fn default_root() -> String {
    ".".to_string()
}

fn default_index() -> String {
    "index.html".to_string()
}

/// WWW redirect mode
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WwwRedirect {
    None,
    ToApex,
    ToWww,
}

/// Subpath configuration for static apps
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubpathConfig {
    pub path: String,
    pub service: String,
    #[serde(default)]
    pub strip_prefix: bool,
    #[serde(default)]
    pub websocket: bool,
}

impl StaticAppManifest {
    /// Validate the static app manifest
    pub fn validate(&self, existing_services: &[String]) -> Result<()> {
        // Name validation
        validate_name(&self.base.name)?;

        // Type must be static
        if !matches!(self.base.app_type, AppType::Static) {
            return Err(HostctlError::validation(
                "Static app manifest must have type 'static'".to_string(),
            ));
        }

        // Domains: at least 1, valid FQDN
        if self.domains.is_empty() {
            return Err(HostctlError::validation(
                "Static app must have at least one domain".to_string(),
            ));
        }
        for domain in &self.domains {
            if !is_valid_domain(domain) {
                return Err(HostctlError::validation(format!(
                    "Invalid domain: {}",
                    domain
                )));
            }
        }

        // WWW redirect enum
        // (handled by serde)

        // Root: relative, no leading / or ..
        if self.root.starts_with('/') || self.root.contains("..") {
            return Err(HostctlError::validation(
                "Root must be relative path without '..'".to_string(),
            ));
        }

        // Headers: no newlines, braces, semicolons
        for (key, value) in &self.headers {
            if key.contains(['\n', '\r', '{', '}', ';'])
                || value.contains(['\n', '\r', '{', '}', ';'])
            {
                return Err(HostctlError::validation(
                    "Header keys/values cannot contain newlines, braces, or semicolons"
                        .to_string(),
                ));
            }
        }

        // Subpaths: service must exist
        for subpath in &self.subpaths {
            if !existing_services.contains(&subpath.service) {
                return Err(HostctlError::validation(format!(
                    "Subpath references unknown service: {}",
                    subpath.service
                )));
            }
        }

        Ok(())
    }
}

/// Web service manifest (app.json in @web-services/<name>/)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebServiceManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Domains (may be empty for private services)
    #[serde(default)]
    pub domains: Vec<String>,

    /// Container image
    pub image: String,

    /// Internal port
    pub internal_port: u16,

    /// Protocol (http, h2c)
    #[serde(default = "default_protocol")]
    pub protocol: String,

    /// WebSocket support
    #[serde(default)]
    pub websocket: bool,

    /// Enable compression
    #[serde(default = "default_true")]
    pub compression: bool,

    /// Network attachments
    #[serde(default)]
    pub networks: Vec<NetworkAttachment>,

    /// Database configuration
    #[serde(default)]
    pub database: Option<DatabaseConfig>,

    /// Health check
    #[serde(default)]
    pub health: Option<HealthConfig>,

    /// Resource limits
    #[serde(default)]
    pub resources: Option<ResourceLimits>,

    /// Publish host port
    #[serde(default)]
    pub publish_host_port: bool,

    /// Bind address for host port
    #[serde(default = "default_publish_bind")]
    pub publish_bind: String,

    /// Env file name
    #[serde(default = "default_env_file")]
    pub env_file: String,
}

fn default_protocol() -> String {
    "http".to_string()
}

fn default_publish_bind() -> String {
    "127.0.0.1".to_string()
}

fn default_env_file() -> String {
    "deployment.env".to_string()
}

/// Network attachment
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAttachment {
    pub name: String,
    #[serde(default)]
    pub alias: Option<String>,
}

/// Database configuration for web service
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseConfig {
    pub engine: DatabaseEngine,
    pub name: String,
}

/// Database engine type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Postgres,
    MariaDB,
}

/// Health check configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthConfig {
    #[serde(default = "default_health_path")]
    pub path: String,
    #[serde(default = "default_health_interval")]
    pub interval_secs: u32,
    #[serde(default = "default_health_timeout")]
    pub timeout_secs: u32,
    #[serde(default = "default_health_startup_timeout")]
    pub startup_timeout_secs: u32,
}

fn default_health_path() -> String {
    "/health".to_string()
}

fn default_health_interval() -> u32 {
    30
}

fn default_health_timeout() -> u32 {
    5
}

fn default_health_startup_timeout() -> u32 {
    90
}

/// Resource limits
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLimits {
    pub memory: String, // e.g., "192m"
    #[serde(default = "default_cpus")]
    pub cpus: f32,
}

fn default_cpus() -> f32 {
    0.5
}

impl WebServiceManifest {
    /// Validate the web service manifest
    pub fn validate(&self, existing_networks: &[String], db_engines: &[DatabaseEngine]) -> Result<()> {
        validate_name(&self.base.name)?;

        if !matches!(self.base.app_type, AppType::Service) {
            return Err(HostctlError::validation(
                "Web service manifest must have type 'service'".to_string(),
            ));
        }

        // Internal port
        if self.internal_port == 0 || self.internal_port > 65535 {
            return Err(HostctlError::validation(
                "internalPort must be 1..=65535".to_string(),
            ));
        }

        // Protocol (web-service.schema.json restricts this to "http")
        if self.protocol != "http" {
            return Err(HostctlError::validation(
                "Protocol must be 'http'".to_string(),
            ));
        }

        // Networks: must exist
        for net in &self.networks {
            if !existing_networks.contains(&net.name) {
                return Err(HostctlError::validation(format!(
                    "Unknown network: {}",
                    net.name
                )));
            }
        }

        // Database config
        if let Some(db) = &self.database {
            if !db_engines.contains(&db.engine) {
                return Err(HostctlError::validation(format!(
                    "Database engine not available: {:?}",
                    db.engine
                )));
            }
            if !DB_NAME_RE.is_match(&db.name) {
                return Err(HostctlError::validation(format!(
                    "Invalid database name: {}",
                    db.name
                )));
            }
        }

        // Resources
        if let Some(res) = &self.resources {
            if !MEMORY_LIMIT_RE.is_match(&res.memory) {
                return Err(HostctlError::validation(format!(
                    "Invalid memory format: {}",
                    res.memory
                )));
            }
            if !(0.05..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "CPUs must be between 0.05 and 4.0".to_string(),
                ));
            }
        }

        // Publish host port
        if self.publish_host_port {
            // Port allocation handled by networking manager
        }

        // Env file
        if self.env_file.contains("..") || self.env_file.starts_with('/') {
            return Err(HostctlError::validation(
                "envFile must be relative path".to_string(),
            ));
        }

        // Domains validation for public services
        if !self.domains.is_empty() {
            for domain in &self.domains {
                if !is_valid_domain(domain) {
                    return Err(HostctlError::validation(format!(
                        "Invalid domain: {}",
                        domain
                    )));
                }
            }
        }

        Ok(())
    }
}

/// Database engine manifest (app.json in @infrastructure/databases/<engine>/)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseEngineManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Engine type
    pub engine: DatabaseEngine,

    /// Version
    pub version: String,

    /// Docker image
    pub image: String,

    /// Internal port
    pub port: u16,

    /// Network name (must be internal)
    pub network: String,

    /// Storage configuration
    pub storage: StorageConfig,

    /// Resource limits
    #[serde(default)]
    pub resources: Option<ResourceLimits>,

    /// Engine-specific settings
    #[serde(default)]
    pub settings: DatabaseSettings,

    /// Backup configuration
    #[serde(default)]
    pub backup: BackupConfig,
}

/// Storage configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConfig {
    pub driver: StorageDriver,
    pub host_path: String,
    pub mount: String,
}

/// Storage driver
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageDriver {
    Bind,
    Volume,
}

/// Database engine settings
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSettings {
    #[serde(default)]
    pub shared_buffers: Option<String>,
    #[serde(default)]
    pub max_connections: Option<u32>,
    #[serde(default)]
    pub work_mem: Option<String>,
    #[serde(default)]
    pub maintenance_work_mem: Option<String>,
}

/// Backup configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BackupConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_backup_schedule")]
    pub schedule_cron: String,
    #[serde(default = "default_backup_retention")]
    pub retention_days: u32,
    #[serde(default)]
    pub external_hook: Option<String>,
}

fn default_backup_schedule() -> String {
    "0 2 * * *".to_string()
}

fn default_backup_retention() -> u32 {
    7
}

impl DatabaseEngineManifest {
    /// Validate the database engine manifest
    pub fn validate(&self, existing_networks: &[String]) -> Result<()> {
        validate_name(&self.base.name)?;

        if !matches!(self.base.app_type, AppType::Database) {
            return Err(HostctlError::validation(
                "Database manifest must have type 'database'".to_string(),
            ));
        }

        // Engine must be postgres or mariadb
        // (handled by enum)

        // Version
        if self.version.is_empty() {
            return Err(HostctlError::validation("Version required".to_string()));
        }

        // Port
        if self.port == 0 || self.port > 65535 {
            return Err(HostctlError::validation("Invalid port".to_string()));
        }

        // Network must be internal
        if !existing_networks.contains(&self.network) {
            return Err(HostctlError::validation(format!(
                "Unknown network: {}",
                self.network
            )));
        }

        // Storage
        if self.storage.host_path.is_empty() || self.storage.mount.is_empty() {
            return Err(HostctlError::validation(
                "Storage hostPath and mount required".to_string(),
            ));
        }

        // Resources
        if let Some(res) = &self.resources {
            if !MEMORY_LIMIT_RE.is_match(&res.memory) {
                return Err(HostctlError::validation(format!(
                    "Invalid memory format: {}",
                    res.memory
                )));
            }
            if !(0.05..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "CPUs must be between 0.05 and 4.0".to_string(),
                ));
            }
        }

        Ok(())
    }
}

/// Named network manifest (@networks/<name>.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkManifest {
    pub schema_version: u32,
    pub name: String,
    #[serde(default = "default_driver")]
    pub driver: String,
    #[serde(default)]
    pub internal: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_driver() -> String {
    "bridge".to_string()
}

impl NetworkManifest {
    /// Validate the network manifest
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;

        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schema version: {}",
                self.schema_version
            )));
        }

        if self.driver != "bridge" {
            return Err(HostctlError::validation(
                "Only 'bridge' driver supported".to_string(),
            ));
        }

        Ok(())
    }
}

/// Validate resource name (SPEC-01.R5, SPEC-01.R6)
pub fn validate_name(name: &str) -> Result<()> {
    // Pattern: ^[a-z][a-z0-9-]{0,39}$
    let name_re = Regex::new(r"^[a-z][a-z0-9-]{0,39}$").unwrap();

    if !name_re.is_match(name) {
        return Err(HostctlError::validation(format!(
            "Invalid name '{}': must be lowercase, start with letter, max 40 chars, alphanumeric + hyphen",
            name
        )));
    }

    // Reserved names (SPEC-01.R6)
    const RESERVED: &[&str] = &["caddy", "hostctl", "hostctl-ui", "localhost", "all"];
    if RESERVED.contains(&name) {
        return Err(HostctlError::validation(format!(
            "Name '{}' is reserved",
            name
        )));
    }

    Ok(())
}

/// Get the project directories for user config (if needed)
pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("com", "hostctl", "hostctl")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_resolve_hostctl_root() {
        // CLI flag takes priority
        let root = resolve_hostctl_root(Some(Path::new("/custom/path"))).unwrap();
        assert_eq!(root, PathBuf::from("/custom/path"));

        // Env var (if set)
        // Note: Can't easily test env var in unit test without setting it
    }

    #[test]
    fn test_default_host_config() {
        let config = HostConfig::default();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_host_config_validation() {
        let mut config = HostConfig::default();

        // Invalid email
        config.acme_email = "invalid".to_string();
        assert!(config.validate().is_err());

        // Invalid retention
        config.acme_email = "test@example.com".to_string();
        config.release_retention = 0;
        assert!(config.validate().is_err());

        config.release_retention = 51;
        assert!(config.validate().is_err());

        // Invalid memory limit
        config.release_retention = 5;
        config.caddy_memory_limit = "invalid".to_string();
        assert!(config.validate().is_err());

        // Valid
        config.caddy_memory_limit = "64m".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_ui_config_validation() {
        let mut ui = UiConfig::default();

        // Invalid listen
        ui.listen = "0.0.0.0:9090".to_string();
        assert!(ui.validate().is_err());

        ui.listen = "127.0.0.1:9090".to_string();
        assert!(ui.validate().is_ok());

        // Public exposure without domain
        ui.public_exposure.enabled = true;
        ui.public_exposure.domain = None;
        assert!(ui.validate().is_err());

        ui.public_exposure.domain = Some("panel.example.com".to_string());
        assert!(ui.validate().is_ok());
    }

    #[test]
    fn test_validate_name() {
        assert!(validate_name("myapp").is_ok());
        assert!(validate_name("my-app-123").is_ok());
        assert!(validate_name("a").is_ok());

        // Invalid: uppercase
        assert!(validate_name("MyApp").is_err());
        // Invalid: starts with number
        assert!(validate_name("123app").is_err());
        // Invalid: special chars
        assert!(validate_name("my_app").is_err());
        // Invalid: too long
        assert!(validate_name(&"a".repeat(41)).is_err());
        // Reserved
        assert!(validate_name("caddy").is_err());
        assert!(validate_name("hostctl").is_err());
    }

    #[test]
    fn test_load_save_host_config() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Ensure config dir
        std::fs::create_dir_all(root.join("@config")).unwrap();

        let config = HostConfig::with_email("test@example.com".to_string());
        save_host_config(root, &config).unwrap();

        let loaded = load_host_config(root).unwrap();
        assert_eq!(loaded.acme_email, "test@example.com");
    }

    #[test]
    fn test_static_app_manifest_validation() {
        let mut manifest = StaticAppManifest {
            base: AppConfig {
                schema_version: 1,
                name: "app".to_string(),
                app_type: AppType::Static,
                enabled: true,
            },
            domains: vec!["app.example.com".to_string()],
            www_redirect: WwwRedirect::None,
            root: ".".to_string(),
            index: "index.html".to_string(),
            spa: true,
            compression: true,
            headers: HashMap::new(),
            subpaths: vec![],
        };

        assert!(manifest.validate(&[]).is_ok());

        // No domains
        manifest.domains = vec![];
        assert!(manifest.validate(&[]).is_err());

        // Invalid domain
        manifest.domains = vec!["invalid".to_string()];
        assert!(manifest.validate(&[]).is_err());
    }

    #[test]
    fn test_web_service_manifest_validation() {
        let mut manifest = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "api".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec!["api.example.com".to_string()],
            image: "ghcr.io/user/api:latest".to_string(),
            internal_port: 3000,
            protocol: "http".to_string(),
            websocket: true,
            compression: true,
            networks: vec![
                NetworkAttachment { name: "public-web".to_string(), alias: Some("api".to_string()) },
                NetworkAttachment { name: "database".to_string(), alias: None },
            ],
            database: Some(DatabaseConfig {
                engine: DatabaseEngine::Postgres,
                name: "api_db".to_string(),
            }),
            health: Some(HealthConfig {
                path: "/health".to_string(),
                interval_secs: 30,
                timeout_secs: 5,
                startup_timeout_secs: 90,
            }),
            resources: Some(ResourceLimits {
                memory: "192m".to_string(),
                cpus: 0.5,
            }),
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        };

        assert!(manifest.validate(
            &["public-web".to_string(), "database".to_string(), "internal".to_string()],
            &[DatabaseEngine::Postgres]
        ).is_ok());

        // Unknown network
        manifest.networks.push(NetworkAttachment { name: "unknown".to_string(), alias: None });
        assert!(manifest.validate(
            &["public-web".to_string(), "database".to_string()],
            &[DatabaseEngine::Postgres]
        ).is_err());
    }
}