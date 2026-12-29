//! Cross-manifest conflict and integrity checks (SPEC-02.R4..R9).
//!
//! Validation is fail-closed: any violation returns `ValidationError`
//! (exit code 2) so callers never update registry/unit/Caddy state.

use std::collections::{HashMap, HashSet};

use crate::core::errors::{HostctlError, Result};
use crate::discovery::scanner::DiscoveredManifests;
use crate::manifest::DatabaseEngine;
use crate::networking::ports::PortAllocations;

/// Validate all cross-manifest rules SPEC-02.R4 through SPEC-02.R9.
pub fn validate_conflicts(
    discovered: &DiscoveredManifests,
    ports: Option<&PortAllocations>,
) -> Result<()> {
    validate_unique_names(discovered)?;
    validate_unique_domains(discovered)?;
    validate_network_references(discovered)?;
    validate_subpath_references(discovered)?;
    validate_database_references(discovered)?;
    validate_host_ports(discovered, ports)?;
    validate_mail_ports(discovered)?;
    Ok(())
}

/// SPEC-02.R4: unique resource names within and across `@statics` and
/// `@web-services`. A duplicate is an error whenever at least one of the
/// colliding resources is enabled.
fn validate_unique_names(discovered: &DiscoveredManifests) -> Result<()> {
    let mut names: HashMap<&str, Vec<(&'static str, bool)>> = HashMap::new();
    for app in &discovered.statics {
        names
            .entry(app.base.name.as_str())
            .or_default()
            .push(("static", app.base.enabled));
    }
    for svc in &discovered.services {
        names
            .entry(svc.base.name.as_str())
            .or_default()
            .push(("service", svc.base.enabled));
    }
    for mail in &discovered.mail_servers {
        names
            .entry(mail.base.name.as_str())
            .or_default()
            .push(("mail", mail.base.enabled));
    }

    for (name, owners) in names {
        if owners.len() > 1 && owners.iter().any(|(_, enabled)| *enabled) {
            return Err(HostctlError::validation(format!(
                "Duplicate resource name '{}' (SPEC-02.R4)",
                name
            )));
        }
    }
    Ok(())
}

/// SPEC-02.R5: no domain collisions across enabled apps/services or with
/// `ui.publicExposure.domain`, including expanded www aliases.
fn validate_unique_domains(discovered: &DiscoveredManifests) -> Result<()> {
    let mut owners: HashMap<String, String> = HashMap::new();

    for app in &discovered.statics {
        if !app.base.enabled {
            continue;
        }
        let owner = format!("static '{}'", app.base.name);
        for domain in app.effective_domains() {
            register_domain(&mut owners, &domain, &owner)?;
        }
    }

    for svc in &discovered.services {
        if !svc.base.enabled {
            continue;
        }
        let owner = format!("service '{}'", svc.base.name);
        let mut local = HashSet::new();
        for domain in &svc.domains {
            let key = domain.to_ascii_lowercase();
            if local.insert(key) {
                register_domain(&mut owners, domain, &owner)?;
            }
        }
    }

    for mail in &discovered.mail_servers {
        if !mail.base.enabled {
            continue;
        }
        let owner = format!("mail '{}'", mail.base.name);
        for hostname in mail.route_hostnames() {
            register_domain(&mut owners, &hostname, &owner)?;
        }
    }

    if let Some(ui_domain) = &discovered.host_config.ui.public_exposure.domain {
        let key = ui_domain.to_ascii_lowercase();
        if let Some(existing) = owners.get(&key) {
            return Err(HostctlError::validation(format!(
                "Domain '{}' collides with ui.publicExposure.domain (already claimed by {}) (SPEC-02.R5)",
                ui_domain, existing
            )));
        }
    }

    Ok(())
}

fn register_domain(owners: &mut HashMap<String, String>, domain: &str, owner: &str) -> Result<()> {
    let key = domain.to_ascii_lowercase();
    if let Some(existing) = owners.get(&key) {
        if existing != owner {
            return Err(HostctlError::validation(format!(
                "Duplicate domain '{}' claimed by {} and {} (SPEC-02.R5)",
                domain, existing, owner
            )));
        }
        return Ok(());
    }
    owners.insert(key, owner.to_string());
    Ok(())
}

/// SPEC-02.R6: every referenced network must exist and be enabled; database
/// engines must attach only to internal, non-public networks.
fn validate_network_references(discovered: &DiscoveredManifests) -> Result<()> {
    let networks: HashMap<&str, &crate::manifest::NetworkManifest> = discovered
        .networks
        .iter()
        .map(|n| (n.name.as_str(), n))
        .collect();

    for svc in &discovered.services {
        if !svc.base.enabled {
            continue;
        }
        for attachment in &svc.networks {
            let Some(network) = networks.get(attachment.name.as_str()) else {
                return Err(HostctlError::validation(format!(
                    "Service '{}' references unknown network '{}' (SPEC-02.R6)",
                    svc.base.name, attachment.name
                )));
            };
            if !network.enabled {
                return Err(HostctlError::validation(format!(
                    "Service '{}' references disabled network '{}' (SPEC-02.R6)",
                    svc.base.name, attachment.name
                )));
            }
        }
    }

    for mail in &discovered.mail_servers {
        if !mail.base.enabled {
            continue;
        }
        for network_name in &mail.networks {
            let Some(network) = networks.get(network_name.as_str()) else {
                return Err(HostctlError::validation(format!(
                    "Mail server '{}' references unknown network '{}' (SPEC-02.R6)",
                    mail.base.name, network_name
                )));
            };
            if !network.enabled {
                return Err(HostctlError::validation(format!(
                    "Mail server '{}' references disabled network '{}' (SPEC-02.R6)",
                    mail.base.name, network_name
                )));
            }
        }
    }

    for db in &discovered.databases {
        if !db.base.enabled {
            continue;
        }
        let Some(network) = networks.get(db.network.as_str()) else {
            return Err(HostctlError::validation(format!(
                "Database engine '{}' references unknown network '{}' (SPEC-02.R6)",
                db.base.name, db.network
            )));
        };
        if !network.enabled {
            return Err(HostctlError::validation(format!(
                "Database engine '{}' references disabled network '{}' (SPEC-02.R6)",
                db.base.name, db.network
            )));
        }
        if !network.internal || network.name == "public-web" {
            return Err(HostctlError::validation(format!(
                "Database engine '{}' must attach to an internal network, not '{}' (CONST-12, SPEC-01.R19)",
                db.base.name, db.network
            )));
        }
    }

    Ok(())
}

/// SPEC-02.R7: static subpaths must target an enabled web service that has an
/// internal port and shares `public-web` with Caddy.
fn validate_subpath_references(discovered: &DiscoveredManifests) -> Result<()> {
    for app in &discovered.statics {
        if !app.base.enabled {
            continue;
        }
        for subpath in &app.subpaths {
            let Some(svc) = discovered
                .services
                .iter()
                .find(|s| s.base.name == subpath.service && s.base.enabled)
            else {
                return Err(HostctlError::validation(format!(
                    "Static app '{}' subpath '{}' references unknown or disabled service '{}' (SPEC-02.R7)",
                    app.base.name, subpath.path, subpath.service
                )));
            };

            if svc.internal_port == 0 {
                return Err(HostctlError::validation(format!(
                    "Static app '{}' subpath '{}' service '{}' has no internalPort (SPEC-02.R7)",
                    app.base.name, subpath.path, subpath.service
                )));
            }

            let shares_public_web = svc
                .networks
                .iter()
                .any(|n| n.name == "public-web");
            if !shares_public_web {
                return Err(HostctlError::validation(format!(
                    "Static app '{}' subpath '{}' service '{}' must share the 'public-web' network with Caddy (SPEC-02.R7)",
                    app.base.name, subpath.path, subpath.service
                )));
            }
        }
    }
    Ok(())
}

/// SPEC-02.R8: referenced DB engine must exist/enabled and the service must
/// join that engine's network.
fn validate_database_references(discovered: &DiscoveredManifests) -> Result<()> {
    for svc in &discovered.services {
        if !svc.base.enabled {
            continue;
        }
        let Some(db_config) = &svc.database else {
            continue;
        };
        let engine = db_config.engine;
        let engine_name = engine_label(engine);

        let Some(engine_manifest) = discovered.databases.iter().find(|d| d.engine == engine) else {
            return Err(HostctlError::validation(format!(
                "Service '{}' references database engine '{}' which is not installed (SPEC-02.R8)",
                svc.base.name, engine_name
            )));
        };
        if !engine_manifest.base.enabled {
            return Err(HostctlError::validation(format!(
                "Service '{}' references disabled database engine '{}' (SPEC-02.R8)",
                svc.base.name, engine_name
            )));
        }

        let on_db_network = svc
            .networks
            .iter()
            .any(|n| n.name == engine_manifest.network);
        if !on_db_network {
            return Err(HostctlError::validation(format!(
                "Service '{}' uses database '{}' but does not join database network '{}' (SPEC-02.R8)",
                svc.base.name, engine_name, engine_manifest.network
            )));
        }
    }
    Ok(())
}

fn engine_label(engine: DatabaseEngine) -> &'static str {
    engine.as_str()
}

/// SPEC-02.R9: no two publishHostPort services may hold the same port in
/// `@runtime/ports.json`.
fn validate_host_ports(
    discovered: &DiscoveredManifests,
    ports: Option<&PortAllocations>,
) -> Result<()> {
    let Some(ports) = ports else {
        return Ok(());
    };

    let mut owners: HashMap<u16, Vec<&str>> = HashMap::new();
    for svc in &discovered.services {
        if !svc.base.enabled || !svc.publish_host_port {
            continue;
        }
        if let Some(port) = ports.allocations.get(&svc.base.name) {
            owners.entry(*port).or_default().push(svc.base.name.as_str());
        }
    }

    for (port, names) in owners {
        if names.len() > 1 {
            return Err(HostctlError::validation(format!(
                "Host port {} is allocated to multiple services with publishHostPort: {} (SPEC-02.R9)",
                port,
                names.join(", ")
            )));
        }
    }
    Ok(())
}

/// SPEC-02.R10: fixed mail host ports allow at most one enabled mail server.
fn validate_mail_ports(discovered: &DiscoveredManifests) -> Result<()> {
    let enabled: Vec<&str> = discovered
        .mail_servers
        .iter()
        .filter(|m| m.base.enabled)
        .map(|m| m.base.name.as_str())
        .collect();
    if enabled.len() > 1 {
        return Err(HostctlError::validation(format!(
            "Only one enabled mail server is allowed per host because fixed mail ports (25, 465, 587, 993, 4190) would collide: {} (SPEC-02.R10)",
            enabled.join(", ")
        )));
    }
    Ok(())
}
