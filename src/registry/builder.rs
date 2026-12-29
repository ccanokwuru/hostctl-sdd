//! Derived registry model and builder (`@runtime/registry.json`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{read_file_string, validate_path_within_root, write_atomic};
use crate::discovery::scanner::DiscoveredManifests;
use crate::networking::ports::PortAllocations;

const REGISTRY_REL_PATH: &str = "@runtime/registry.json";

/// Network membership entry in the derived registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkMembership {
    pub internal: bool,
    pub members: Vec<String>,
}

/// Derived registry entry for a static app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryStatic {
    pub name: String,
    pub domains: Vec<String>,
    pub current_release: Option<String>,
    pub enabled: bool,
}

/// Derived registry entry for a web service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryService {
    pub name: String,
    pub domains: Vec<String>,
    pub image: String,
    pub networks: Vec<String>,
    pub host_port: Option<u16>,
    pub enabled: bool,
}

/// Derived registry entry for a database engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryDatabase {
    pub engine: String,
    pub enabled: bool,
    pub network: String,
    pub provisioned_dbs: Vec<String>,
}

/// Derived registry entry for a mail server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryMailServer {
    pub name: String,
    pub engine: String,
    pub hostname: String,
    pub domains: Vec<String>,
    pub image: String,
    pub networks: Vec<String>,
    pub proxy_port: u16,
    pub enabled: bool,
}

/// Derived registry entry for a declarative extension template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryExtension {
    pub name: String,
    pub version: String,
    pub kind: String,
    pub enabled: bool,
}

/// Derived registry (`@runtime/registry.json`, matches `registry.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DerivedRegistry {
    pub schema_version: u32,
    pub generated_at: String,
    pub networks: BTreeMap<String, NetworkMembership>,
    pub statics: Vec<RegistryStatic>,
    pub services: Vec<RegistryService>,
    pub databases: Vec<RegistryDatabase>,
    pub mail_servers: Vec<RegistryMailServer>,
    pub extensions: Vec<RegistryExtension>,
}

impl DerivedRegistry {
    /// Validate the registry shape.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(HostctlError::validation(format!(
                "Unsupported registry schemaVersion: {} (expected 1)",
                self.schema_version
            )));
        }
        if chrono::DateTime::parse_from_rfc3339(&self.generated_at).is_err() {
            return Err(HostctlError::validation(format!(
                "Invalid registry generatedAt timestamp: {}",
                self.generated_at
            )));
        }
        for db in &self.databases {
            if !matches!(db.engine.as_str(), "postgres" | "mariadb") {
                return Err(HostctlError::validation(format!(
                    "Invalid database engine in registry: {}",
                    db.engine
                )));
            }
        }
        for mail in &self.mail_servers {
            if mail.engine != "uwumail" {
                return Err(HostctlError::validation(format!(
                    "Invalid mail engine in registry: {}",
                    mail.engine
                )));
            }
        }
        for ext in &self.extensions {
            if ext.kind != "service-template" {
                return Err(HostctlError::validation(format!(
                    "Invalid extension kind in registry: {}",
                    ext.kind
                )));
            }
        }
        Ok(())
    }
}

/// Path to `@runtime/registry.json`.
pub fn registry_path(root: &Path) -> PathBuf {
    root.join(REGISTRY_REL_PATH)
}

/// Build the derived registry from validated manifests, optional port
/// allocations, and on-disk release pointers. Does not write to disk.
pub fn build_registry(
    root: &Path,
    discovered: &DiscoveredManifests,
    ports: Option<&PortAllocations>,
) -> Result<DerivedRegistry> {
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    build_registry_with_timestamp(root, discovered, ports, timestamp)
}

/// Build the derived registry with an explicit `generatedAt` timestamp
/// (useful for deterministic tests).
pub fn build_registry_with_timestamp(
    root: &Path,
    discovered: &DiscoveredManifests,
    ports: Option<&PortAllocations>,
    generated_at: impl Into<String>,
) -> Result<DerivedRegistry> {
    // Networks: only enabled network manifests exist as active resources.
    let mut networks: BTreeMap<String, NetworkMembership> = BTreeMap::new();
    for network in &discovered.networks {
        if !network.enabled {
            continue;
        }
        let mut members: BTreeSet<String> = BTreeSet::new();
        if network.name == "public-web" {
            members.insert("caddy".to_string());
        }
        for svc in &discovered.services {
            if svc.base.enabled && svc.networks.iter().any(|a| a.name == network.name) {
                members.insert(svc.base.name.clone());
            }
        }
        for db in &discovered.databases {
            if db.base.enabled && db.network == network.name {
                members.insert(db.base.name.clone());
            }
        }
        for mail in &discovered.mail_servers {
            if mail.base.enabled && mail.networks.iter().any(|n| n == &network.name) {
                members.insert(mail.base.name.clone());
            }
        }
        networks.insert(
            network.name.clone(),
            NetworkMembership {
                internal: network.internal,
                members: members.into_iter().collect(),
            },
        );
    }

    let mut statics: Vec<RegistryStatic> = Vec::new();
    for app in &discovered.statics {
        let app_dir = root.join("@statics").join(&app.base.name);
        let current_release = resolve_current_release(&app_dir)?;
        statics.push(RegistryStatic {
            name: app.base.name.clone(),
            domains: app.domains.clone(),
            current_release,
            enabled: app.base.enabled,
        });
    }
    statics.sort_by(|a, b| a.name.cmp(&b.name));

    let mut services: Vec<RegistryService> = Vec::new();
    for svc in &discovered.services {
        let host_port = if svc.publish_host_port {
            ports.and_then(|p| p.allocations.get(&svc.base.name).copied())
        } else {
            None
        };
        services.push(RegistryService {
            name: svc.base.name.clone(),
            domains: svc.domains.clone(),
            image: svc.image.clone(),
            networks: svc.networks.iter().map(|n| n.name.clone()).collect(),
            host_port,
            enabled: svc.base.enabled,
        });
    }
    services.sort_by(|a, b| a.name.cmp(&b.name));

    let mut databases: Vec<RegistryDatabase> = Vec::new();
    for db in &discovered.databases {
        let mut provisioned: BTreeSet<String> = BTreeSet::new();
        for svc in &discovered.services {
            if let Some(db_config) = &svc.database {
                if db_config.engine == db.engine {
                    provisioned.insert(db_config.name.clone());
                }
            }
        }
        databases.push(RegistryDatabase {
            engine: db.engine.as_str().to_string(),
            enabled: db.base.enabled,
            network: db.network.clone(),
            provisioned_dbs: provisioned.into_iter().collect(),
        });
    }
    databases.sort_by(|a, b| a.engine.cmp(&b.engine));

    let mut mail_servers: Vec<RegistryMailServer> = Vec::new();
    for mail in &discovered.mail_servers {
        mail_servers.push(RegistryMailServer {
            name: mail.base.name.clone(),
            engine: mail.engine.as_str().to_string(),
            hostname: mail.hostname.clone(),
            domains: mail.domains.clone(),
            image: mail.image.clone(),
            networks: mail.networks.clone(),
            proxy_port: mail.proxy_port,
            enabled: mail.base.enabled,
        });
    }
    mail_servers.sort_by(|a, b| a.name.cmp(&b.name));

    let mut extensions: Vec<RegistryExtension> = discovered
        .extensions
        .iter()
        .map(|ext| RegistryExtension {
            name: ext.name.clone(),
            version: ext.version.clone(),
            kind: ext.kind.as_str().to_string(),
            enabled: ext.enabled,
        })
        .collect();
    extensions.sort_by(|a, b| a.name.cmp(&b.name));

    let registry = DerivedRegistry {
        schema_version: 1,
        generated_at: generated_at.into(),
        networks,
        statics,
        services,
        databases,
        mail_servers,
        extensions,
    };
    registry.validate()?;
    Ok(registry)
}

/// Resolve `@statics/<name>/current` symlink to the release directory name.
fn resolve_current_release(app_dir: &Path) -> Result<Option<String>> {
    let link_path = app_dir.join("current");
    let metadata = match fs::symlink_metadata(&link_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(HostctlError::io_error(format!(
                "Failed to inspect current release {}: {}",
                link_path.display(),
                e
            )))
        }
    };

    if !metadata.file_type().is_symlink() {
        // Unprivileged Windows development fallback: `core::fs::atomic_symlink`
        // copies the release directory and records the active id in a marker.
        let marker = app_dir.join(".hostctl-current");
        return match fs::read_to_string(marker) {
            Ok(value) => {
                let id = value.trim();
                if id.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(id.to_string()))
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Ok(None),
        };
    }

    let target = fs::read_link(&link_path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read current release symlink {}: {}",
            link_path.display(),
            e
        ))
    })?;
    let resolved = if target.is_absolute() {
        target.clone()
    } else {
        app_dir.join(&target)
    };

    // SPEC-01.R2: reject symlinks escaping the app directory.
    if app_dir.exists() {
        validate_path_within_root(app_dir, &resolved)?;
    }

    Ok(target
        .file_name()
        .or_else(|| resolved.file_name())
        .map(|name| name.to_string_lossy().into_owned()))
}

/// Serialize and atomically write `@runtime/registry.json`.
pub fn write_registry(root: &Path, registry: &DerivedRegistry) -> Result<()> {
    registry.validate()?;
    let content = serde_json::to_vec_pretty(registry).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize registry.json: {}", e))
    })?;
    let mut with_newline = content;
    with_newline.push(b'\n');
    write_atomic(&registry_path(root), &with_newline)
}

/// Read and validate `@runtime/registry.json`.
pub fn load_registry(root: &Path) -> Result<DerivedRegistry> {
    let path = registry_path(root);
    if !path.exists() {
        return Err(HostctlError::not_found(format!(
            "Registry not found at {} (run 'hostctl scan')",
            path.display()
        )));
    }
    let content = read_file_string(root, Path::new(REGISTRY_REL_PATH))?;
    let registry: DerivedRegistry = serde_json::from_str(&content)
        .map_err(|e| HostctlError::validation(format!("Failed to parse registry.json: {}", e)))?;
    registry.validate()?;
    Ok(registry)
}
