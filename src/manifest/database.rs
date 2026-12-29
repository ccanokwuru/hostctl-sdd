//! Database engine manifest (`@infrastructure/databases/<engine>/app.json`,
//! `database.schema.json`).

use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    reject_parent_dir, validate_memory_limit, validate_network_name, AppConfig, AppType,
    DatabaseEngine, ResourceLimits, MANIFEST_SCHEMA_VERSION,
};

lazy_static! {
    static ref SHARED_BUFFERS_RE: Regex = Regex::new(r"^[1-9][0-9]*(MB|GB)$").unwrap();
    static ref WORK_MEM_RE: Regex = Regex::new(r"^[1-9][0-9]*(KB|MB)$").unwrap();
    static ref MAINT_WORK_MEM_RE: Regex = Regex::new(r"^[1-9][0-9]*(MB|GB)$").unwrap();
    static ref STORAGE_MOUNT_RE: Regex = Regex::new(r"^/.*").unwrap();
}

/// Storage driver for database persistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageDriver {
    Bind,
    Volume,
}

/// Storage configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConfig {
    pub driver: StorageDriver,
    pub host_path: String,
    pub mount: String,
}

/// Engine-specific database settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_buffers: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_mem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_work_mem: Option<String>,
}

/// Backup configuration for a database engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupConfig {
    pub enabled: bool,
    #[serde(default = "default_backup_schedule")]
    pub schedule_cron: String,
    pub retention_days: u32,
    #[serde(default)]
    pub external_hook: Option<String>,
}

fn default_backup_schedule() -> String {
    "0 2 * * *".to_string()
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            schedule_cron: default_backup_schedule(),
            retention_days: 7,
            external_hook: None,
        }
    }
}

/// Database engine manifest (app.json in @infrastructure/databases/<engine>/).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseEngineManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Engine type.
    pub engine: DatabaseEngine,

    /// Engine version string.
    pub version: String,

    /// Container image.
    pub image: String,

    /// Internal port (5432 for postgres, 3306 for mariadb).
    pub port: u16,

    /// Network name (must be internal and never public-web).
    pub network: String,

    /// Storage configuration.
    pub storage: StorageConfig,

    /// Resource limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceLimits>,

    /// Engine-specific settings.
    #[serde(default)]
    pub settings: DatabaseSettings,

    /// Backup configuration.
    #[serde(default)]
    pub backup: BackupConfig,
}

impl DatabaseEngineManifest {
    /// Validate fields without cross-manifest network references.
    pub fn validate_syntax(&self) -> Result<()> {
        if self.base.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.base.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }

        if !matches!(self.base.name.as_str(), "postgres" | "mariadb") {
            return Err(HostctlError::validation(format!(
                "Invalid database manifest name '{}': must be 'postgres' or 'mariadb'",
                self.base.name
            )));
        }

        if !matches!(self.base.app_type, AppType::Database) {
            return Err(HostctlError::validation(
                "Database manifest must have type 'database'".to_string(),
            ));
        }

        if self.base.name != self.engine.as_str() {
            return Err(HostctlError::validation(format!(
                "Database manifest name '{}' must match engine '{}'",
                self.base.name,
                self.engine.as_str()
            )));
        }

        if self.version.is_empty() || self.version.len() > 32 {
            return Err(HostctlError::validation(
                "Database version must be 1..=32 characters".to_string(),
            ));
        }

        if self.image.len() < 3 || self.image.len() > 512 {
            return Err(HostctlError::validation(format!(
                "Invalid database image '{}': length must be 3..=512",
                self.image
            )));
        }

        if !matches!(self.port, 5432 | 3306) {
            return Err(HostctlError::validation(format!(
                "Invalid database port {}: must be 5432 or 3306",
                self.port
            )));
        }

        validate_network_name(&self.network)?;
        if self.network == "public-web" {
            return Err(HostctlError::validation(
                "Database engine MUST NOT attach to 'public-web' (CONST-12)".to_string(),
            ));
        }

        if self.storage.host_path.is_empty() {
            return Err(HostctlError::validation(
                "storage.hostPath must not be empty".to_string(),
            ));
        }
        reject_parent_dir(&self.storage.host_path, "storage.hostPath")?;

        // SPEC-06.R5: each engine owns a dedicated directory under @data/.
        let required_host_path = format!("@data/{}", self.engine.as_str());
        if self.storage.host_path != required_host_path {
            return Err(HostctlError::validation(format!(
                "Database storage.hostPath for '{}' must be '{}' (separate storage per engine, SPEC-06.R5)",
                self.engine.as_str(),
                required_host_path
            )));
        }

        if !STORAGE_MOUNT_RE.is_match(&self.storage.mount) {
            return Err(HostctlError::validation(format!(
                "storage.mount '{}' must be an absolute container path",
                self.storage.mount
            )));
        }
        reject_parent_dir(&self.storage.mount, "storage.mount")?;

        if let Some(res) = &self.resources {
            validate_memory_limit(&res.memory)?;
            if !(0.1..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "Database CPUs must be between 0.1 and 4.0".to_string(),
                ));
            }
        }

        if let Some(shared_buffers) = &self.settings.shared_buffers {
            if !SHARED_BUFFERS_RE.is_match(shared_buffers) {
                return Err(HostctlError::validation(format!(
                    "Invalid settings.sharedBuffers '{}' (expected e.g. '96MB' or '1GB')",
                    shared_buffers
                )));
            }
        }
        if let Some(max_connections) = self.settings.max_connections {
            if !(5..=500).contains(&max_connections) {
                return Err(HostctlError::validation(
                    "settings.maxConnections must be between 5 and 500".to_string(),
                ));
            }
        }
        if let Some(work_mem) = &self.settings.work_mem {
            if !WORK_MEM_RE.is_match(work_mem) {
                return Err(HostctlError::validation(format!(
                    "Invalid settings.workMem '{}' (expected e.g. '2MB' or '512KB')",
                    work_mem
                )));
            }
        }
        if let Some(maint) = &self.settings.maintenance_work_mem {
            if !MAINT_WORK_MEM_RE.is_match(maint) {
                return Err(HostctlError::validation(format!(
                    "Invalid settings.maintenanceWorkMem '{}' (expected e.g. '32MB' or '1GB')",
                    maint
                )));
            }
        }

        if !(1..=365).contains(&self.backup.retention_days) {
            return Err(HostctlError::validation(
                "backup.retentionDays must be between 1 and 365".to_string(),
            ));
        }

        Ok(())
    }

    /// Validate the database engine manifest against existing networks.
    pub fn validate(&self, existing_networks: &[String]) -> Result<()> {
        self.validate_syntax()?;

        if !existing_networks.contains(&self.network) {
            return Err(HostctlError::validation(format!(
                "Unknown network: {}",
                self.network
            )));
        }

        Ok(())
    }
}
