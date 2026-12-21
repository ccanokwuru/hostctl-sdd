//! Web service manifest (`@web-services/<name>/app.json`, `web-service.schema.json`).

use std::collections::HashMap;

use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    reject_parent_dir, validate_database_name, validate_domains, validate_headers,
    validate_memory_limit, validate_name, validate_network_name, AppConfig, AppType,
    MANIFEST_SCHEMA_VERSION,
};

lazy_static! {
    static ref HEALTH_PATH_RE: Regex = Regex::new(r"^/[a-zA-Z0-9/_.-]*$").unwrap();
    static ref ENV_FILE_RE: Regex = Regex::new(r"^[a-zA-Z0-9._-]+$").unwrap();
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

fn default_memory() -> String {
    "192m".to_string()
}

fn default_cpus() -> f32 {
    0.5
}

/// Database engine supported by hostctl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Postgres,
    MariaDB,
}

impl DatabaseEngine {
    /// Canonical manifest string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            DatabaseEngine::Postgres => "postgres",
            DatabaseEngine::MariaDB => "mariadb",
        }
    }
}

/// Network attachment for a web service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAttachment {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// Database configuration for a web service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseConfig {
    pub engine: DatabaseEngine,
    pub name: String,
}

/// Health check configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Resource limits (memory/cpu).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLimits {
    #[serde(default = "default_memory")]
    pub memory: String,
    #[serde(default = "default_cpus")]
    pub cpus: f32,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            memory: default_memory(),
            cpus: default_cpus(),
        }
    }
}

/// Web service manifest (app.json in @web-services/<name>/).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebServiceManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Domains (may be empty for private services).
    #[serde(default)]
    pub domains: Vec<String>,

    /// Container image reference.
    pub image: String,

    /// Internal container port.
    pub internal_port: u16,

    /// Protocol (only "http" supported).
    #[serde(default = "default_protocol")]
    pub protocol: String,

    /// WebSocket support.
    #[serde(default)]
    pub websocket: bool,

    /// Enable compression.
    #[serde(default = "default_true")]
    pub compression: bool,

    /// Custom response headers.
    #[serde(default)]
    pub headers: HashMap<String, String>,

    /// Network attachments.
    pub networks: Vec<NetworkAttachment>,

    /// Optional per-app database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<DatabaseConfig>,

    /// Optional health check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthConfig>,

    /// Resource limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceLimits>,

    /// Publish an optional host port (31000..=31999).
    #[serde(default)]
    pub publish_host_port: bool,

    /// Bind address when publishing host port.
    #[serde(default = "default_publish_bind")]
    pub publish_bind: String,

    /// Relative env file name in the service directory.
    #[serde(default = "default_env_file")]
    pub env_file: String,
}

fn default_true() -> bool {
    true
}

impl WebServiceManifest {
    /// Validate fields without cross-manifest network/database references.
    pub fn validate_syntax(&self) -> Result<()> {
        if self.base.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.base.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }

        validate_name(&self.base.name)?;

        if !matches!(self.base.app_type, AppType::Service) {
            return Err(HostctlError::validation(
                "Web service manifest must have type 'service'".to_string(),
            ));
        }

        validate_domains(&self.domains, true)?;

        if self.image.len() < 3 || self.image.len() > 512 {
            return Err(HostctlError::validation(format!(
                "Invalid image '{}': length must be 3..=512",
                self.image
            )));
        }

        if self.internal_port == 0 {
            return Err(HostctlError::validation(
                "internalPort must be 1..=65535".to_string(),
            ));
        }

        if self.protocol != "http" {
            return Err(HostctlError::validation(
                "Protocol must be 'http'".to_string(),
            ));
        }

        validate_headers(&self.headers)?;

        if self.networks.is_empty() {
            return Err(HostctlError::validation(
                "Web service must declare at least one network".to_string(),
            ));
        }
        for net in &self.networks {
            validate_network_name(&net.name)?;
            if let Some(alias) = &net.alias {
                validate_name(alias)?;
            }
        }

        if let Some(db) = &self.database {
            validate_database_name(&db.name)?;
        }

        if let Some(health) = &self.health {
            if !HEALTH_PATH_RE.is_match(&health.path) {
                return Err(HostctlError::validation(format!(
                    "Invalid health path '{}'",
                    health.path
                )));
            }
            if !(5..=300).contains(&health.interval_secs) {
                return Err(HostctlError::validation(
                    "health.intervalSecs must be between 5 and 300".to_string(),
                ));
            }
            if !(1..=60).contains(&health.timeout_secs) {
                return Err(HostctlError::validation(
                    "health.timeoutSecs must be between 1 and 60".to_string(),
                ));
            }
            if !(10..=600).contains(&health.startup_timeout_secs) {
                return Err(HostctlError::validation(
                    "health.startupTimeoutSecs must be between 10 and 600".to_string(),
                ));
            }
        }

        if let Some(res) = &self.resources {
            validate_memory_limit(&res.memory)?;
            if !(0.05..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "CPUs must be between 0.05 and 4.0".to_string(),
                ));
            }
        }

        if !matches!(self.publish_bind.as_str(), "127.0.0.1" | "0.0.0.0") {
            return Err(HostctlError::validation(
                "publishBind must be '127.0.0.1' or '0.0.0.0'".to_string(),
            ));
        }

        if !ENV_FILE_RE.is_match(&self.env_file)
            || self.env_file == ".."
            || self.env_file.contains("..")
        {
            return Err(HostctlError::validation(format!(
                "Invalid envFile '{}': must be a relative filename in the service directory",
                self.env_file
            )));
        }
        reject_parent_dir(&self.env_file, "envFile")?;

        Ok(())
    }

    /// Validate the web service manifest against existing networks and DB engines.
    pub fn validate(
        &self,
        existing_networks: &[String],
        db_engines: &[DatabaseEngine],
    ) -> Result<()> {
        self.validate_syntax()?;

        for net in &self.networks {
            if !existing_networks.contains(&net.name) {
                return Err(HostctlError::validation(format!(
                    "Unknown network: {}",
                    net.name
                )));
            }
        }

        if let Some(db) = &self.database {
            if !db_engines.contains(&db.engine) {
                return Err(HostctlError::validation(format!(
                    "Database engine not available: {}",
                    db.engine.as_str()
                )));
            }
        }

        Ok(())
    }
}
