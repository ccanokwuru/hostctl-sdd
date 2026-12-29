//! Lightweight sync/reconcile helpers used by the Web UI and CLI.

use std::path::Path;

use serde::Serialize;

use crate::core::config::{load_host_config, HostConfig};
use crate::core::errors::{HostctlError, Result};
use crate::discovery::{validate_conflicts, DiscoveryManager};
use crate::networking::ports::load_ports;
use crate::registry::{build_registry, write_registry};
use crate::routing::{apply_routes, compile_routes_from_root, write_staging, RealCaddyCli};

/// Result summary returned by `POST /api/v1/sync`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub networks: usize,
    pub databases: usize,
    pub statics: usize,
    pub services: usize,
    pub mail_servers: usize,
    pub routes_staged: bool,
    pub caddy_reloaded: bool,
    pub caddy_error: Option<String>,
}

/// Re-scan manifests, validate conflicts, rebuild/write `@runtime/registry.json`,
/// and stage compiled routes. If `try_caddy` is true, run the full safe
/// validate/reload pipeline and record any Caddy error in the summary.
pub async fn sync_root(root: &Path, try_caddy: bool) -> Result<SyncSummary> {
    let discovered = DiscoveryManager::scan(root)?;
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())?;
    let registry = build_registry(root, &discovered, ports.as_ref())?;
    write_registry(root, &registry)?;

    let compiled = compile_routes_from_root(root)?;
    write_staging(root, &compiled)?;
    let mut summary = SyncSummary {
        networks: registry.networks.len(),
        databases: registry.databases.len(),
        statics: registry.statics.len(),
        services: registry.services.len(),
        mail_servers: registry.mail_servers.len(),
        routes_staged: true,
        caddy_reloaded: false,
        caddy_error: None,
    };

    if try_caddy {
        // Load the host config (also determines the configured OCI runtime).
        let host = load_host_config(root)?;
        let runtime = host.runtime.resolve();
        let caddy = RealCaddyCli::new(&runtime);
        match apply_routes(root, &compiled, &caddy).await {
            Ok(()) => summary.caddy_reloaded = true,
            Err(err) => {
                // Keep the registry/staging update, surface the Caddy failure.
                summary.caddy_error = Some(err.to_string());
            }
        }
    }
    Ok(summary)
}

/// Compile and apply routes through the SPEC-04.R8 safe pipeline, returning
/// Caddy errors to the caller.
pub async fn reload_routes(root: &Path) -> Result<()> {
    let compiled = compile_routes_from_root(root)?;
    let host = load_host_config(root)?;
    let runtime = host.runtime.resolve();
    let caddy = RealCaddyCli::new(&runtime);
    apply_routes(root, &compiled, &caddy).await?;
    Ok(())
}

/// Convenience for CLI callers that need the Caddy error surfaced.
pub fn ensure_host_config_loaded(root: &Path) -> Result<()> {
    load_host_config(root).map(|_| ())
}

/// Validate cross-manifest conflicts (including public UI domain collisions)
/// for a candidate `host.json` before it is persisted.
pub fn validate_config_conflicts(root: &Path, config: &HostConfig) -> Result<()> {
    let mut discovered = DiscoveryManager::scan(root)?;
    discovered.host_config = config.clone();
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())
}

/// Validate an override listen address for `ui serve --listen`.
pub fn validate_listen_addr(addr: &str) -> Result<()> {
    let regex = regex::Regex::new(r"^127\.0\.0\.1:[1-9][0-9]{0,4}$").unwrap();
    if !regex.is_match(addr) {
        return Err(HostctlError::validation(format!(
            "UI listen address must be 127.0.0.1:<port>, got: {}",
            addr
        )));
    }
    Ok(())
}
