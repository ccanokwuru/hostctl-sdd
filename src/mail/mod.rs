//! Mail server lifecycle module (SPEC-12, ADR-008).

pub mod config;
pub mod install;
pub mod runtime;

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic};
use crate::manifest::MailServerManifest;

pub use crate::manifest::{MailEngine, MailServerManifest as MailManifest, MailTlsMode};
pub use config::render_mail_config;
pub use install::{
    build_mail_manifest, install_mail_server, install_mail_server_with_dirs,
    list_mail_manifests, load_mail_manifest, mail_config_path, mail_data_dir, mail_manifest_path,
    save_mail_manifest, validate_mail_conflicts, MailDirs, MailInstallOptions, MailInstallResult,
    MailManifestSpec,
};
pub use runtime::{MailRuntime, MockMailRuntime, RealMailRuntime};

/// Directory holding mail server manifests/configs.
pub fn mail_infra_dir(root: &Path) -> PathBuf {
    root.join("@infrastructure/mail")
}

/// Container name for a mail server.
pub fn container_name(name: &str) -> String {
    format!("hostctl-mail-{name}")
}

/// Staged unit path for a mail server.
pub fn unit_filename(name: &str) -> String {
    format!("hostctl-mail-{name}.service")
}

pub(crate) fn ensure_public_web_network(root: &Path, dry_run: bool) -> Result<PathBuf> {
    let path = root.join("@networks/public-web.json");
    if path.is_file() {
        return Ok(path);
    }
    if dry_run {
        return Ok(path);
    }
    let manifest = crate::manifest::NetworkManifest {
        schema_version: crate::manifest::MANIFEST_SCHEMA_VERSION,
        name: "public-web".to_string(),
        driver: "bridge".to_string(),
        internal: false,
        enabled: true,
    };
    manifest.validate()?;
    let mut content = serde_json::to_vec_pretty(&manifest).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize network manifest: {}", e))
    })?;
    content.push(b'\n');
    if let Some(parent) = path.parent() {
        ensure_dir_default(parent)?;
    }
    write_atomic(&path, &content)?;
    Ok(path)
}

fn network_enabled(root: &Path, network: &str) -> Result<bool> {
    let path = root.join("@networks").join(format!("{network}.json"));
    if !path.is_file() {
        return Ok(false);
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read network manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    let manifest: crate::manifest::NetworkManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid network manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    manifest.validate()?;
    Ok(manifest.enabled)
}

pub(crate) fn check_mail_networks(root: &Path, manifest: &MailServerManifest) -> Result<()> {
    for network in &manifest.networks {
        let path = root.join("@networks").join(format!("{network}.json"));
        if network == "public-web" && !path.exists() {
            // install_mail_server creates the default public-web manifest.
            continue;
        }
        if !network_enabled(root, network)? {
            return Err(HostctlError::validation(format!(
                "Mail server '{}' references unknown or disabled network '{}' (SPEC-02.R6)",
                manifest.base.name, network
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
