//! Shared native systemd unit rendering helpers for database engine services.
//!
//! Every generated unit carries the managed marker and content hash required
//! by SPEC-03.R1. Database units never publish host ports and only attach to an
//! internal network (CONST-12). Units invoke the configured OCI runtime binary
//! directly, so the same rendering shape works for Podman and Docker.

use std::path::Path;

use crate::core::config::HostConfig;
use crate::manifest::{DatabaseEngineManifest, StorageDriver};
use crate::runtime::Runtime;
use crate::units::renderer::runtime_env_lines;

use super::mariadb;
use super::postgres;
use super::DatabaseEngine;

/// Managed marker header required on every hostctl-generated unit.
pub const MANAGED_HEADER: &str = "# Managed by hostctl - DO NOT EDIT";
/// SHA256 header prefix.
pub const SHA256_HEADER_PREFIX: &str = "# hostctl-sha256:";

/// Compute SHA256 hex digest of unit body content.
pub fn compute_content_hash(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Wrap a unit body with the managed marker + sha256 header.
pub fn build_managed_unit(body: &str) -> String {
    let hash = compute_content_hash(body);
    format!(
        "{}\n{} {}\n\n{}",
        MANAGED_HEADER, SHA256_HEADER_PREFIX, hash, body
    )
}

/// Resolve a manifest hostPath (e.g. `@data/postgres`) against HOSTCTL_ROOT.
pub fn resolve_host_path(root: &Path, host_path: &str) -> String {
    let path = if Path::new(host_path).is_absolute() {
        Path::new(host_path).to_path_buf()
    } else {
        root.join(host_path.trim_start_matches(['/', '\\']))
    };
    path.to_string_lossy().replace('\\', "/")
}

/// Render the native systemd `.service` unit for an arbitrary database
/// manifest using the configured OCI runtime backend.
pub fn render_database_service_unit(
    manifest: &DatabaseEngineManifest,
    root: &Path,
    runtime: &Runtime,
) -> crate::core::errors::Result<String> {
    match manifest.engine {
        DatabaseEngine::Postgres => postgres::render_service_unit(manifest, root, runtime),
        DatabaseEngine::MariaDB => mariadb::render_service_unit(manifest, root, runtime),
    }
}

/// Backwards-compatible alias for [`render_database_service_unit`] using the
/// default Podman runtime.
pub fn render_database_container(
    manifest: &DatabaseEngineManifest,
    root: &Path,
) -> crate::core::errors::Result<String> {
    render_database_service_unit(manifest, root, &Runtime::podman())
}

/// Native systemd unit filename for an engine
/// (`hostctl-db-<engine>.service`).
pub fn service_unit_filename(engine: DatabaseEngine) -> String {
    format!("hostctl-db-{}.service", engine.as_str())
}

/// Backwards-compatible alias for [`service_unit_filename`].
pub fn container_filename(engine: DatabaseEngine) -> String {
    service_unit_filename(engine)
}

/// Systemd service unit name for an engine.
pub fn service_name(engine: DatabaseEngine) -> String {
    format!("hostctl-db-{}.service", engine.as_str())
}

/// Render the native oneshot network service unit used by `db install`.
pub fn render_network_unit(
    name: &str,
    driver: &str,
    internal: bool,
    runtime: &Runtime,
) -> String {
    crate::units::renderer::render_network_unit(name, driver, internal, runtime)
}

/// Backwards-compatible network unit renderer resolving the runtime from the
/// host configuration.
pub fn render_network_container(
    name: &str,
    driver: &str,
    internal: bool,
    host: &HostConfig,
) -> String {
    render_network_unit(name, driver, internal, &host.runtime.resolve())
}

/// Return true when the manifest uses a named volume rather than a bind mount.
pub fn uses_named_volume(manifest: &DatabaseEngineManifest) -> bool {
    matches!(manifest.storage.driver, StorageDriver::Volume)
}

/// Shared renderer for database engine native systemd service units.
pub(crate) fn render_engine_service_unit(
    manifest: &DatabaseEngineManifest,
    root: &Path,
    exec_line: &str,
    runtime: &Runtime,
) -> crate::core::errors::Result<String> {
    manifest.validate_syntax()?;

    if manifest.engine.as_str() != manifest.base.name {
        return Err(crate::core::errors::HostctlError::validation(format!(
            "Database manifest name '{}' does not match engine '{}'",
            manifest.base.name,
            manifest.engine.as_str()
        )));
    }

    let engine_str = manifest.engine.as_str();
    let network = &manifest.network;
    let binary = runtime.binary();
    let env_file = root
        .join("@infrastructure/databases")
        .join(engine_str)
        .join("deployment.env")
        .to_string_lossy()
        .replace('\\', "/");

    let volume = match manifest.storage.driver {
        StorageDriver::Bind => format!(
            "{}:{}:Z",
            resolve_host_path(root, &manifest.storage.host_path),
            manifest.storage.mount
        ),
        StorageDriver::Volume => format!(
            "hostctl-db-{}-data:{}:Z",
            engine_str, manifest.storage.mount
        ),
    };

    let memory = manifest
        .resources
        .as_ref()
        .map(|r| r.memory.as_str())
        .unwrap_or("256m");
    let cpus = manifest
        .resources
        .as_ref()
        .map(|r| r.cpus)
        .unwrap_or(0.4);

    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push(format!("Description=hostctl database engine {engine_str}"));
    lines.push(format!("Wants=hostctl-net-{network}.service"));
    lines.push(format!("After=hostctl-net-{network}.service"));
    lines.push(String::new());
    lines.push("[Service]".to_string());
    lines.extend(runtime_env_lines(runtime));
    lines.push(format!("ExecStartPre={binary} pull {}", manifest.image));
    lines.push(format!(
        "ExecStart={binary} run --name hostctl-db-{engine_str} --network hostctl-net-{network} --network-alias {engine_str} --env-file {env_file} -v {volume} --memory {memory} --cpus {cpus} {} {exec_line}",
        manifest.image
    ));
    lines.push(format!(
        "ExecStop=-{binary} stop --time 30 hostctl-db-{engine_str}"
    ));
    lines.push(format!("ExecStopPost=-{binary} rm -f hostctl-db-{engine_str}"));
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());
    lines.push(String::new());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    let body = lines.join("\n");
    let unit = build_managed_unit(&body);

    // CONST-12 / SPEC-06: database engines must never publish host ports or
    // attach to the public edge network.
    debug_assert!(!unit.contains(" -p "));
    debug_assert!(!unit.contains("PublishPort="));
    debug_assert_ne!(manifest.network, "public-web");

    Ok(unit)
}
