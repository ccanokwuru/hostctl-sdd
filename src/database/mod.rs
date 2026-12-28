//! Database lifecycle module (Phase 4, SPEC-06, ADR-006).
//!
//! Optional global Postgres 17 / MariaDB 11.4 engines, per-app provisioning
//! with least-privilege roles, masked connection display, compressed backups
//! with retention/hooks, and destructive restore/drop gates.

pub mod backup;
pub mod credentials;
pub mod guard;
pub mod install;
pub mod mariadb;
pub mod postgres;
pub mod provision;
pub mod quadlet;
pub mod runtime;
pub mod timer;

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic};

pub use crate::manifest::{DatabaseEngine, DatabaseEngineManifest};

/// Path to an engine manifest: `@infrastructure/databases/<engine>/app.json`.
pub fn engine_manifest_path(root: &Path, engine: &str) -> PathBuf {
    root.join("@infrastructure/databases")
        .join(engine)
        .join("app.json")
}

/// Load and validate an engine manifest by engine.
pub fn load_engine_manifest(
    root: &Path,
    engine: DatabaseEngine,
) -> Result<DatabaseEngineManifest> {
    let path = engine_manifest_path(root, engine.as_str());
    if !path.is_file() {
        return Err(HostctlError::not_found(format!(
            "Database engine '{}' is not installed at {} (run 'hostctl db install {}')",
            engine.as_str(),
            path.display(),
            engine.as_str()
        )));
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read database manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    let manifest: DatabaseEngineManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid database manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    manifest.validate_syntax()?;
    Ok(manifest)
}

/// Atomically write an engine manifest.
pub fn save_engine_manifest(root: &Path, manifest: &DatabaseEngineManifest) -> Result<()> {
    manifest.validate_syntax()?;
    let engine = manifest.engine.as_str();
    if manifest.base.name != engine {
        return Err(HostctlError::validation(format!(
            "Database manifest name '{}' must match engine '{}'",
            manifest.base.name, engine
        )));
    }
    let path = engine_manifest_path(root, engine);
    if let Some(parent) = path.parent() {
        ensure_dir_default(parent)?;
    }
    let mut content = serde_json::to_vec_pretty(manifest).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize database manifest: {}", e))
    })?;
    content.push(b'\n');
    write_atomic(&path, &content)
}

/// List all database engine manifests under `@infrastructure/databases/`,
/// including disabled engines. Results are sorted by engine name.
pub fn list_engine_manifests(root: &Path) -> Result<Vec<DatabaseEngineManifest>> {
    let dir = root.join("@infrastructure/databases");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read databases directory {}: {}",
                dir.display(),
                e
            ))
        })?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let app_json = path.join("app.json");
        if !app_json.is_file() {
            continue;
        }
        let content = fs::read_to_string(&app_json).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read database manifest {}: {}",
                app_json.display(),
                e
            ))
        })?;
        let manifest: DatabaseEngineManifest = serde_json::from_str(&content).map_err(|e| {
            HostctlError::validation(format!(
                "Invalid database manifest {}: {}",
                app_json.display(),
                e
            ))
        })?;
        manifest.validate_syntax()?;
        out.push(manifest);
    }
    out.sort_by(|a, b| a.base.name.cmp(&b.base.name));
    Ok(out)
}

/// Container name for a managed database engine.
pub fn container_name(engine: DatabaseEngine) -> String {
    format!("hostctl-db-{}", engine.as_str())
}

/// Directory holding backups for an engine.
pub fn backups_dir(root: &Path, engine: DatabaseEngine) -> PathBuf {
    root.join("@data/backups").join(engine.as_str())
}

/// Directory holding engine superuser env files.
pub fn engine_config_dir(root: &Path, engine: DatabaseEngine) -> PathBuf {
    root.join("@infrastructure/databases").join(engine.as_str())
}
