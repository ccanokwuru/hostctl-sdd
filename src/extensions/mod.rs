//! Declarative extension loading and `hostctl ext apply` materialization
//! (SPEC-13, ADR-009).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic, write_secret};
use crate::discovery::{validate_conflicts, DiscoveryManager};
use crate::manifest::ExtensionManifest;
use crate::networking::ports::load_ports;

/// Directory holding extension manifests.
pub fn extensions_dir(root: &Path) -> PathBuf {
    root.join("@extensions")
}

/// Path to one extension manifest.
pub fn extension_manifest_path(root: &Path, name: &str) -> PathBuf {
    extensions_dir(root).join(name).join("extension.json")
}

/// Load and validate one extension by name.
pub fn load_extension(root: &Path, name: &str) -> Result<ExtensionManifest> {
    crate::manifest::validate_name(name)?;
    let path = extension_manifest_path(root, name);
    if !path.is_file() {
        return Err(HostctlError::not_found(format!(
            "Extension '{}' not found at {}",
            name,
            path.display()
        )));
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read extension manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    let manifest: ExtensionManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid extension manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    manifest.validate_syntax()?;
    Ok(manifest)
}

/// List all extension manifests, sorted by name.
pub fn list_extensions(root: &Path) -> Result<Vec<ExtensionManifest>> {
    DiscoveryManager::scan(root).map(|d| d.extensions)
}

/// Result of materializing an extension as a normal web service manifest.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionApplyResult {
    pub extension: String,
    pub version: String,
    pub name: String,
    pub image: String,
    pub internal_port: u16,
    pub domains: Vec<String>,
    pub manifest_path: String,
    pub env_path: String,
    pub dry_run: bool,
}

/// Materialize `@web-services/<name>/app.json` from an enabled extension.
///
/// All validation (including cross-manifest conflict checks) happens before
/// the first write. `--dry-run` performs no filesystem mutations.
pub fn apply_extension(
    root: &Path,
    extension_name: &str,
    app_name: &str,
    domains: Vec<String>,
    image_override: Option<&str>,
    dry_run: bool,
) -> Result<ExtensionApplyResult> {
    crate::manifest::validate_name(app_name)?;
    let extension = load_extension(root, extension_name)?;
    if !extension.enabled {
        return Err(HostctlError::validation(format!(
            "Extension '{}' is disabled",
            extension.name
        )));
    }

    let manifest = extension.to_service_manifest(app_name, domains, image_override)?;
    let mut discovered = DiscoveryManager::scan(root)?;

    let mut names = HashSet::new();
    names.extend(discovered.statics.iter().map(|a| a.base.name.clone()));
    names.extend(discovered.services.iter().map(|s| s.base.name.clone()));
    names.extend(discovered.mail_servers.iter().map(|m| m.base.name.clone()));
    if names.contains(app_name) {
        return Err(HostctlError::already_exists(format!(
            "Resource '{}' already exists under @statics, @web-services, or @infrastructure/mail",
            app_name
        )));
    }

    // Validate the candidate state exactly as sync would, before writing.
    discovered.services.push(manifest.clone());
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())?;

    let app_dir = root.join("@web-services").join(app_name);
    let manifest_path = app_dir.join("app.json");
    let env_path = app_dir.join(&manifest.env_file);

    if !dry_run {
        ensure_dir_default(&app_dir)?;
        let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
        json.push(b'\n');
        write_atomic(&manifest_path, &json)?;
        if !env_path.exists() {
            write_secret(&env_path, b"")?;
        }
    }

    Ok(ExtensionApplyResult {
        extension: extension.name,
        version: extension.version,
        name: manifest.base.name,
        image: manifest.image,
        internal_port: manifest.internal_port,
        domains: manifest.domains,
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        env_path: env_path.to_string_lossy().into_owned(),
        dry_run,
    })
}

#[cfg(test)]
mod tests;
