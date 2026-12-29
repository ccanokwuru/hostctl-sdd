//! Discovery scanner for `@networks/`, `@infrastructure/databases/`,
//! `@statics/`, and `@web-services/` (SPEC-02).
//!
//! The scanner only reads JSON manifests. It NEVER executes, sources, or
//! evaluates any file found inside app directories (`CONST-09`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use tracing::warn;

use crate::core::config::{load_host_config, HostConfig};
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::validate_path_within_root;
use crate::manifest::{
    DatabaseEngineManifest, ExtensionManifest, MailServerManifest, NetworkManifest,
    StaticAppManifest, WebServiceManifest,
};

/// Result of scanning all authoritative manifests under `HOSTCTL_ROOT`.
#[derive(Debug, Clone)]
pub struct DiscoveredManifests {
    pub host_config: HostConfig,
    pub networks: Vec<NetworkManifest>,
    pub databases: Vec<DatabaseEngineManifest>,
    pub statics: Vec<StaticAppManifest>,
    pub services: Vec<WebServiceManifest>,
    pub mail_servers: Vec<MailServerManifest>,
    pub extensions: Vec<ExtensionManifest>,
}

/// Discovery scanner façade (SPEC-02).
pub struct DiscoveryManager;

impl DiscoveryManager {
    /// Scan `HOSTCTL_ROOT` and return all parsed, syntactically validated manifests.
    ///
    /// Cross-manifest conflict validation is performed separately by
    /// [`crate::discovery::conflict::validate_conflicts`].
    pub fn scan(root: &Path) -> Result<DiscoveredManifests> {
        let host_config = load_host_config(root)?;
        let networks = scan_networks(root)?;
        let databases = scan_databases(root)?;
        let statics = scan_statics(root)?;
        let services = scan_services(root)?;
        let mail_servers = scan_mail_servers(root)?;
        let extensions = scan_extensions(root)?;

        Ok(DiscoveredManifests {
            host_config,
            networks,
            databases,
            statics,
            services,
            mail_servers,
            extensions,
        })
    }
}

/// Convenience wrapper around [`DiscoveryManager::scan`].
pub fn scan(root: &Path) -> Result<DiscoveredManifests> {
    DiscoveryManager::scan(root)
}

fn parse_manifest<T: DeserializeOwned>(path: &Path, kind: &str) -> Result<T> {
    let content = fs::read_to_string(path).map_err(|e| {
        HostctlError::io_error(format!("Failed to read {} manifest {}: {}", kind, path.display(), e))
    })?;
    serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid {} manifest {}: {}",
            kind,
            path.display(),
            e
        ))
    })
}

/// Read a manifest file after confirming it stays inside the allowed root/dir.
fn read_manifest_guarded<T: DeserializeOwned>(
    containing_root: &Path,
    manifest_path: &Path,
    kind: &str,
) -> Result<T> {
    let safe_path = validate_path_within_root(containing_root, manifest_path)?;
    parse_manifest(&safe_path, kind)
}

fn sorted_entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(read_dir) => {
            let mut entries: Vec<fs::DirEntry> = Vec::new();
            for entry in read_dir {
                let entry = entry.map_err(|e| {
                    HostctlError::io_error(format!(
                        "Failed to read directory entry in {}: {}",
                        dir.display(),
                        e
                    ))
                })?;
                entries.push(entry);
            }
            entries.sort_by_key(|e| e.file_name());
            Ok(entries)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(HostctlError::io_error(format!(
            "Failed to read directory {}: {}",
            dir.display(),
            e
        ))),
    }
}

fn scan_networks(root: &Path) -> Result<Vec<NetworkManifest>> {
    let networks_dir = root.join("@networks");
    if !networks_dir.exists() {
        return Ok(Vec::new());
    }

    let mut networks = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for entry in sorted_entries(&networks_dir)? {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        if !file_name.ends_with(".json") {
            continue;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let manifest: NetworkManifest = read_manifest_guarded(root, &path, "network")?;
        manifest.validate()?;

        let stem = Path::new(&file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if stem != manifest.name {
            return Err(HostctlError::validation(format!(
                "Network manifest file '{}' must be named '{}.json'",
                file_name, manifest.name
            )));
        }
        if !seen.insert(manifest.name.clone()) {
            return Err(HostctlError::validation(format!(
                "Duplicate network manifest '{}'",
                manifest.name
            )));
        }
        networks.push(manifest);
    }

    networks.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(networks)
}

/// List visible resource subdirectories under `root/<rel>` (ignores hidden and
/// non-directory entries, and rejects symlinks escaping `root`).
fn resource_dirs(root: &Path, rel: &str) -> Result<Vec<(String, PathBuf)>> {
    let base = root.join(rel);
    if !base.exists() {
        return Ok(Vec::new());
    }
    validate_path_within_root(root, &base)?;

    let mut dirs = Vec::new();
    for entry in sorted_entries(&base)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let canonical = validate_path_within_root(root, &path)?;
        dirs.push((name, canonical));
    }
    Ok(dirs)
}

fn scan_databases(root: &Path) -> Result<Vec<DatabaseEngineManifest>> {
    let mut databases = Vec::new();
    for (dir_name, dir_path) in resource_dirs(root, "@infrastructure/databases")? {
        let app_json = dir_path.join("app.json");
        if !app_json.is_file() {
            warn!(
                "Ignoring database directory '{}': missing app.json",
                dir_path.display()
            );
            continue;
        }
        let manifest: DatabaseEngineManifest =
            read_manifest_guarded(&dir_path, &app_json, "database")?;
        manifest.validate_syntax()?;
        if manifest.base.name != dir_name {
            return Err(HostctlError::validation(format!(
                "Database directory '{}' does not match manifest name '{}' (SPEC-01.R7)",
                dir_name, manifest.base.name
            )));
        }
        databases.push(manifest);
    }
    databases.sort_by(|a, b| a.base.name.cmp(&b.base.name));
    Ok(databases)
}

fn scan_statics(root: &Path) -> Result<Vec<StaticAppManifest>> {
    let mut statics = Vec::new();
    for (dir_name, dir_path) in resource_dirs(root, "@statics")? {
        let app_json = dir_path.join("app.json");
        if !app_json.is_file() {
            warn!(
                "Ignoring static app directory '{}': missing app.json",
                dir_path.display()
            );
            continue;
        }
        let manifest: StaticAppManifest = read_manifest_guarded(&dir_path, &app_json, "static app")?;
        manifest.validate_syntax()?;
        if manifest.base.name != dir_name {
            return Err(HostctlError::validation(format!(
                "Static app directory '{}' does not match manifest name '{}' (SPEC-01.R7)",
                dir_name, manifest.base.name
            )));
        }
        statics.push(manifest);
    }
    statics.sort_by(|a, b| a.base.name.cmp(&b.base.name));
    Ok(statics)
}

fn scan_extensions(root: &Path) -> Result<Vec<ExtensionManifest>> {
    let mut extensions = Vec::new();
    for (dir_name, dir_path) in resource_dirs(root, "@extensions")? {
        let manifest_path = dir_path.join("extension.json");
        if !manifest_path.is_file() {
            warn!(
                "Ignoring extension directory '{}': missing extension.json",
                dir_path.display()
            );
            continue;
        }
        let manifest: ExtensionManifest =
            read_manifest_guarded(&dir_path, &manifest_path, "extension")?;
        manifest.validate_syntax()?;
        if manifest.name != dir_name {
            return Err(HostctlError::validation(format!(
                "Extension directory '{}' does not match manifest name '{}' (SPEC-13.R1)",
                dir_name, manifest.name
            )));
        }
        extensions.push(manifest);
    }
    extensions.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(extensions)
}

fn scan_mail_servers(root: &Path) -> Result<Vec<MailServerManifest>> {
    let mut mail_servers = Vec::new();
    for (dir_name, dir_path) in resource_dirs(root, "@infrastructure/mail")? {
        let app_json = dir_path.join("app.json");
        if !app_json.is_file() {
            warn!(
                "Ignoring mail server directory '{}': missing app.json",
                dir_path.display()
            );
            continue;
        }
        let manifest: MailServerManifest =
            read_manifest_guarded(&dir_path, &app_json, "mail server")?;
        manifest.validate_syntax()?;
        if manifest.base.name != dir_name {
            return Err(HostctlError::validation(format!(
                "Mail server directory '{}' does not match manifest name '{}' (SPEC-01.R7)",
                dir_name, manifest.base.name
            )));
        }
        mail_servers.push(manifest);
    }
    mail_servers.sort_by(|a, b| a.base.name.cmp(&b.base.name));
    Ok(mail_servers)
}

fn scan_services(root: &Path) -> Result<Vec<WebServiceManifest>> {
    let mut services = Vec::new();
    for (dir_name, dir_path) in resource_dirs(root, "@web-services")? {
        let app_json = dir_path.join("app.json");
        if !app_json.is_file() {
            warn!(
                "Ignoring web service directory '{}': missing app.json",
                dir_path.display()
            );
            continue;
        }
        let manifest: WebServiceManifest =
            read_manifest_guarded(&dir_path, &app_json, "web service")?;
        manifest.validate_syntax()?;
        if manifest.base.name != dir_name {
            return Err(HostctlError::validation(format!(
                "Web service directory '{}' does not match manifest name '{}' (SPEC-01.R7)",
                dir_name, manifest.base.name
            )));
        }
        services.push(manifest);
    }
    services.sort_by(|a, b| a.base.name.cmp(&b.base.name));
    Ok(services)
}
