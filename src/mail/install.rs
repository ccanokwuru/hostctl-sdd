//! `hostctl mail install <name>` orchestration (SPEC-12.R10).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic, write_secret};
use crate::mail::config::render_mail_config;
use crate::mail::runtime::MailRuntime;
use crate::mail::{
    check_mail_networks, container_name, ensure_public_web_network, mail_infra_dir, unit_filename,
};
use crate::manifest::{
    AppConfig, AppType, MailEngine, MailServerManifest, MailTlsMode, MANIFEST_SCHEMA_VERSION,
};
use crate::units::renderer::{render_mail_service_unit, render_network_unit};
use crate::database::timer::systemd_user_dir;

/// Target directory for installed native systemd user units.
#[derive(Debug, Clone)]
pub struct MailDirs {
    pub systemd_user_dir: PathBuf,
}

impl Default for MailDirs {
    fn default() -> Self {
        Self {
            systemd_user_dir: systemd_user_dir(),
        }
    }
}

/// Options controlling `mail install`.
#[derive(Debug, Clone, Default)]
pub struct MailInstallOptions {
    pub dry_run: bool,
}

/// Inputs shared by CLI `mail install` and the Web UI form.
#[derive(Debug, Clone, Default)]
pub struct MailManifestSpec {
    pub name: String,
    pub hostname: Option<String>,
    pub domains: Vec<String>,
    pub image: Option<String>,
    pub tls_mode: Option<MailTlsMode>,
    pub managesieve: Option<bool>,
    pub trusted_proxies: Vec<String>,
}

/// Build a mail manifest from an existing install (if any) plus overrides.
///
/// Shared by `hostctl mail install` and `POST /mail/install`.
pub fn build_mail_manifest(root: &Path, spec: &MailManifestSpec) -> Result<MailServerManifest> {
    let existing = match load_mail_manifest(root, &spec.name) {
        Ok(manifest) => Some(manifest),
        Err(HostctlError::NotFound(_)) => None,
        Err(e) => return Err(e),
    };

    let hostname = spec
        .hostname
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| existing.as_ref().map(|m| m.hostname.clone()))
        .ok_or_else(|| {
            HostctlError::validation("--hostname is required on first mail install".to_string())
        })?;
    let domains = if !spec.domains.is_empty() {
        spec.domains.clone()
    } else if let Some(manifest) = &existing {
        manifest.domains.clone()
    } else {
        return Err(HostctlError::validation(
            "at least one --domain is required on first mail install".to_string(),
        ));
    };

    let mut manifest = existing.unwrap_or_else(|| MailServerManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: spec.name.clone(),
            app_type: AppType::Mail,
            enabled: true,
        },
        engine: MailEngine::UwuMail,
        hostname: hostname.clone(),
        domains: domains.clone(),
        image: "ghcr.io/minifyx/uwumail-server:latest".to_string(),
        proxy_port: 8080,
        networks: vec!["public-web".to_string()],
        resources: None,
        managesieve: true,
        tls_mode: MailTlsMode::Acme,
        trusted_proxies: Vec::new(),
        env_file: "deployment.env".to_string(),
    });

    manifest.base.enabled = true;
    manifest.hostname = hostname;
    manifest.domains = domains;
    if let Some(image) = spec.image.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        manifest.image = image.to_string();
    }
    if let Some(mode) = spec.tls_mode {
        manifest.tls_mode = mode;
    }
    if let Some(managesieve) = spec.managesieve {
        manifest.managesieve = managesieve;
    }
    if !spec.trusted_proxies.is_empty() {
        manifest.trusted_proxies = spec.trusted_proxies.clone();
    }
    manifest.validate_syntax()?;
    Ok(manifest)
}

/// Reject installing a second enabled mail server (fixed ports, SPEC-02.R10).
pub fn validate_mail_conflicts(root: &Path, manifest: &MailServerManifest) -> Result<()> {
    let discovered = crate::discovery::DiscoveryManager::scan(root)?;
    let owner = discovered
        .mail_servers
        .iter()
        .find(|m| m.base.name == manifest.base.name);
    if owner.is_none() {
        if let Some(other) = discovered
            .mail_servers
            .iter()
            .find(|m| m.base.enabled && m.base.name != manifest.base.name)
        {
            return Err(HostctlError::validation(format!(
                "Mail server '{}' conflicts with enabled mail server '{}' (fixed ports 25/465/587/993; SPEC-02.R10)",
                manifest.base.name, other.base.name
            )));
        }
    }
    Ok(())
}

/// Result of `mail install`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailInstallResult {
    pub name: String,
    pub engine: String,
    pub hostname: String,
    pub domains: Vec<String>,
    pub image: String,
    pub manifest_path: String,
    pub config_path: String,
    pub env_path: String,
    pub unit_path: String,
    pub unit: String,
    pub dry_run: bool,
}

pub fn mail_manifest_path(root: &Path, name: &str) -> PathBuf {
    mail_infra_dir(root).join(name).join("app.json")
}

pub fn mail_config_path(root: &Path, name: &str) -> PathBuf {
    mail_infra_dir(root).join(name).join("config.toml")
}

pub fn mail_data_dir(root: &Path, name: &str) -> PathBuf {
    root.join("@data/mail").join(name)
}

fn mail_env_path(root: &Path, name: &str, env_file: &str) -> PathBuf {
    mail_infra_dir(root).join(name).join(env_file)
}

/// Load and validate a mail server manifest by name.
pub fn load_mail_manifest(root: &Path, name: &str) -> Result<MailServerManifest> {
    let path = mail_manifest_path(root, name);
    if !path.is_file() {
        return Err(HostctlError::not_found(format!(
            "Mail server '{}' is not installed at {} (run 'hostctl mail install {} ...')",
            name,
            path.display(),
            name
        )));
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read mail manifest {}: {}",
            path.display(),
            e
        ))
    })?;
    let manifest: MailServerManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!("Invalid mail manifest {}: {}", path.display(), e))
    })?;
    manifest.validate_syntax()?;
    Ok(manifest)
}

/// Atomically write a mail server manifest.
pub fn save_mail_manifest(root: &Path, manifest: &MailServerManifest) -> Result<()> {
    manifest.validate_syntax()?;
    let path = mail_manifest_path(root, &manifest.base.name);
    if let Some(parent) = path.parent() {
        ensure_dir_default(parent)?;
    }
    let mut content = serde_json::to_vec_pretty(manifest).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize mail manifest: {}", e))
    })?;
    content.push(b'\n');
    write_atomic(&path, &content)
}

/// List all mail manifests under `@infrastructure/mail/`, sorted by name.
pub fn list_mail_manifests(root: &Path) -> Result<Vec<MailServerManifest>> {
    let dir = mail_infra_dir(root);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read mail directory {}: {}",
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
        if !path.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let app_json = path.join("app.json");
        if !app_json.is_file() {
            continue;
        }
        let content = fs::read_to_string(&app_json).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read mail manifest {}: {}",
                app_json.display(),
                e
            ))
        })?;
        let manifest: MailServerManifest = serde_json::from_str(&content).map_err(|e| {
            HostctlError::validation(format!(
                "Invalid mail manifest {}: {}",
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

/// Install/reinstall a UwUMail server workload.
pub fn install_mail_server(
    root: &Path,
    host_config: &HostConfig,
    manifest: &MailServerManifest,
    runtime: &dyn MailRuntime,
    options: &MailInstallOptions,
) -> Result<MailInstallResult> {
    let dirs = MailDirs::default();
    install_mail_server_with_dirs(root, host_config, manifest, runtime, options, &dirs)
}

/// Like [`install_mail_server`] with explicit unit/systemd target directory.
pub fn install_mail_server_with_dirs(
    root: &Path,
    host_config: &HostConfig,
    manifest: &MailServerManifest,
    runtime: &dyn MailRuntime,
    options: &MailInstallOptions,
    dirs: &MailDirs,
) -> Result<MailInstallResult> {
    manifest.validate_syntax()?;
    check_mail_networks(root, manifest)?;

    let name = &manifest.base.name;
    let manifest_path = mail_manifest_path(root, name);
    let config_path = mail_config_path(root, name);
    let env_path = mail_env_path(root, name, &manifest.env_file);
    let data_dir = mail_data_dir(root, name);
    let unit_file = unit_filename(name);
    let unit_name = container_name(name);
    let unit_path = dirs.systemd_user_dir.join(&unit_file);

    let oci_runtime = host_config.runtime.resolve();
    let config_toml = render_mail_config(manifest, host_config);
    let container_unit = render_mail_service_unit(manifest, root, &oci_runtime);
    let network_unit = render_network_unit("public-web", "bridge", false, &oci_runtime);

    if options.dry_run {
        return Ok(MailInstallResult {
            name: name.clone(),
            engine: manifest.engine.as_str().to_string(),
            hostname: manifest.hostname.clone(),
            domains: manifest.domains.clone(),
            image: manifest.image.clone(),
            manifest_path: manifest_path.to_string_lossy().into_owned(),
            config_path: config_path.to_string_lossy().into_owned(),
            env_path: env_path.to_string_lossy().into_owned(),
            unit_path: unit_path.to_string_lossy().into_owned(),
            unit: unit_name,
            dry_run: true,
        });
    }

    // Pull before any disk mutation so a failed pull leaves no half-state.
    runtime.pull_image(&manifest.image)?;

    ensure_public_web_network(root, false)?;
    save_mail_manifest(root, manifest)?;
    let infra_dir = mail_infra_dir(root).join(name);
    ensure_dir_default(&infra_dir)?;
    write_atomic(&config_path, config_toml.as_bytes())?;
    if !env_path.exists() {
        write_secret(&env_path, b"")?;
    }
    ensure_dir_default(&data_dir)?;

    let staged_mail = root.join("@units/mail");
    let staged_networks = root.join("@units/networks");
    ensure_dir_default(&staged_mail)?;
    ensure_dir_default(&staged_networks)?;
    ensure_dir_default(&dirs.systemd_user_dir)?;

    let network_file = "hostctl-net-public-web.service";
    write_atomic(&staged_networks.join(network_file), network_unit.as_bytes())?;
    write_atomic(&dirs.systemd_user_dir.join(network_file), network_unit.as_bytes())?;
    write_atomic(&staged_mail.join(&unit_file), container_unit.as_bytes())?;
    write_atomic(&dirs.systemd_user_dir.join(&unit_file), container_unit.as_bytes())?;

    runtime.daemon_reload()?;
    runtime.start_unit(&unit_name)?;

    Ok(MailInstallResult {
        name: name.clone(),
        engine: manifest.engine.as_str().to_string(),
        hostname: manifest.hostname.clone(),
        domains: manifest.domains.clone(),
        image: manifest.image.clone(),
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        env_path: env_path.to_string_lossy().into_owned(),
        unit_path: unit_path.to_string_lossy().into_owned(),
        unit: unit_name,
        dry_run: false,
    })
}
