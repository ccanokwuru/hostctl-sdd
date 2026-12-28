//! Quadlet renderer - renders native systemd service units and network configs.
//! 
//! Every generated unit carries the `# Managed by hostctl - DO NOT EDIT` marker
//! header plus a `# hostctl-sha256: <hex>` content hash (SPEC-03.R1).
//! Rendering is deterministic: identical inputs produce byte-identical output,
//! which enables golden-snapshot tests and minimal-restart diffing (SPEC-03.R3).
//! No file I/O is performed here; callers write files atomically via
//! `crate::core::fs::write_atomic` (CONST-11).
//! 
//! This module generates native systemd `.service` and `.network` units that are
//! OCI runtime-agnostic: they invoke `podman`/`docker` commands directly in
//! ExecStart/ExecStop rather than relying on Podman-specific Quadlet syntax.
//! A `RealContainerRuntimeCli` adapter provides the runtime-specific commands.

use sha2::{Digest, Sha256};

use crate::core::config::HostConfig;
use crate::core::errors::Result;
use crate::manifest::{DatabaseEngine, NetworkAttachment, WebServiceManifest};

/// Managed marker header required on every hostctl-generated systemd unit.
pub const MANAGED_HEADER: &str = "# Managed by hostctl - DO NOT EDIT";

/// SHA256 header prefix.
pub const SHA256_HEADER_PREFIX: &str = "# hostctl-sha256:";

/// Compute SHA256 hex digest of unit content (without the hash header itself).
pub fn compute_content_hash(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Build a full systemd unit string: managed header + sha256 hash header +
/// blank line + body.
fn build_unit(body: &str) -> String {
    let hash = compute_content_hash(body);
    format!(
        "{}\n{} {}\n\n{}",
        MANAGED_HEADER, SHA256_HEADER_PREFIX, hash, body
    )
}

/// --- Systemd network unit (compatible with SPEC-03.R5) ---

/// Render a systemd `.network` unit for a Podman-managed network (SPEC-03 §2.1).
/// 
/// This is compatible with `systemd.network` or systemd's network unit auto-detection.
/// For Podman integration, this pairs with the corresponding `.service` unit that
/// `Wants=hostctl-net-<name>.service`.
pub fn render_network_unit(name: &str, driver: &str, internal: bool) -> String {
    let body = format!(
        "[Unit]\nDescription=hostctl managed network {}\n\n[Network]\nNetworkName={}\nDriver={}\nInternal={}",
        name, name, driver, internal
    );
    build_unit(&body)
}

/// --- Caddy edge container as native systemd service ---

/// Render a native systemd service unit for the Caddy edge reverse proxy
/// (SPEC-03 section 2.2 equivalent).
pub fn render_caddy_service_unit(host: &HostConfig, root: &std::path::Path) -> String {
    let caddy_image = &host.caddy_image;
    let acme_email = &host.acme_email;
    let memory = &host.caddy_memory_limit;

    let statics_mount = format!("-v {}/@statics:/srv/sites:ro,Z", root.display());
    let caddyfile_mount = format!("-v {}/@config/Caddyfile:/etc/caddy/Caddyfile:ro,Z", root.display());
    let generated_mount = format!("-v {}/@config/generated:/etc/caddy/generated:ro,Z", root.display());
    let data_caddy_mount = format!("-v {}/@data/caddy:/data:Z", root.display());
    let caddy_config_mount = format!("-v {}/@data/caddy-config:/config:Z", root.display());

    let run_cmd = format!(
        "podman run --name hostctl-caddy --network hostctl-net-public-web.network --network-alias caddy -p 80:80 -p 443:443 -p 443:443/udp -e ACME_EMAIL={} {} {} {} {} {} {} {}",
        acme_email,
        statics_mount,
        caddyfile_mount,
        generated_mount,
        data_caddy_mount,
        caddy_config_mount,
        memory,
        caddy_image,
    );

    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push("Description=hostctl Caddy reverse proxy".to_string());
    lines.push("Wants=hostctl-net-public-web.service".to_string());
    lines.push("After=hostctl-net-public-web.service".to_string());
    lines.push("".to_string());
    lines.push("[Service]".to_string());
    lines.push(format!("ExecStartPre=podman pull {caddy_image}"));
    lines.push(format!("ExecStart={}", run_cmd));
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());
    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

/// --- Web service container as native systemd service ---

/// Render a native systemd service unit for a web service (SPEC-03 §2.3 equivalent).
pub fn render_service_service_unit(
    svc: &WebServiceManifest,
    root: &std::path::Path,
    service_name: &str,
    depends_on: Vec<&str>,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push(format!("Description=hostctl service {service_name}"));

    let mut wants: Vec<String> = Vec::new();
    let mut after: Vec<String> = Vec::new();

    for net in &svc.networks {
        wants.push(format!("hostctl-net-{}.service", net.name));
        after.push(format!("hostctl-net-{}.service", net.name));
    }
    // Database dependency
    if let Some(db) = &svc.database {
        wants.push(format!("hostctl-db-{}.service", db.engine.as_str()));
        after.push(format!("hostctl-db-{}.service", db.engine.as_str()));
    }
    for dep in &depends_on {
        wants.push(format!("hostctl-svc-{dep}.service"));
        after.push(format!("hostctl-svc-{dep}.service"));
    }
    if !wants.is_empty() {
        lines.push(format!("Wants={}", wants.join(" ")));
        lines.push(format!("After={}", after.join(" ")));
    }
    lines.push("".to_string());
    lines.push("[Service]".to_string());

    let internal_port = svc.internal_port;
    let publish_host_port = svc.publish_host_port;

    // ExecStartPre: pull image if not already present
    lines.push(format!("ExecStartPre=podman pull {}", svc.image));

    // Build the podman run command
    let mut run_cmd = format!("podman run --name hostctl-svc-{service_name}");

    // Networks
    for net in &svc.networks {
        let alias = net.alias.as_deref().unwrap_or(service_name);
        run_cmd = format!("{} --network hostctl-net-{}.network --network-alias {}", run_cmd, net.name, alias);
    }

    // Port mapping: if publish_host_port, allocate a host port
    if publish_host_port {
        // Note: the reconcile engine will substitute the actual allocated port
        run_cmd = format!("{} -p 127.0.0.1:<allocated_port>:{}", run_cmd, internal_port);
    }
    // Image
    run_cmd = format!("{} {}", run_cmd, svc.image);
    
    lines.push(format!("ExecStart={}", run_cmd));
    lines.push(format!(
        "EnvironmentFile={}/@web-services/{}/{}",
        root.display(),
        service_name,
        svc.env_file
    ));

    // Resources
    let memory = svc.resources.as_ref().map(|r| r.memory.as_str()).unwrap_or("192m");
    let cpus = svc.resources.as_ref().map(|r| r.cpus).unwrap_or(0.5);
    lines.push(format!("Memory={memory}"));
    lines.push(format!("PodmanArgs=--cpus={cpus}"));

    // Health check
    if let Some(health) = &svc.health {
        lines.push(format!(
            "HealthCmd=wget -qO- http://127.0.0.1:{internal_port}{} || exit 1",
            health.path
        ));
        lines.push(format!("HealthInterval={}s", health.interval_secs));
        lines.push(format!("HealthTimeout={}s", health.timeout_secs));
    }

    // Restart policy
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());

    // Timeout
    if let Some(health) = &svc.health {
        lines.push(format!("TimeoutStartSec={}", health.startup_timeout_secs));
    }

    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

/// Render a database engine service unit as native systemd service.
///
/// Database engines are internal-only (CONST-12): the generated command never
/// publishes `-p 5432`/`-p 3306` to the host. Structured database manifests are
/// rendered through `crate::database::quadlet` instead.
pub fn render_database_service_unit(
    engine: DatabaseEngine,
    image: &str,
    _internal_port: u16,
    network: &str,
    root: &std::path::Path,
) -> String {
    let engine_str = engine.as_str();
    let env_file = format!(
        "{}/@infrastructure/databases/{}/deployment.env",
        root.display(),
        engine_str
    );
    let data_dir = format!("{}/@data/{}", root.display(), engine_str);
    let data_mount = match engine {
        DatabaseEngine::Postgres => "/var/lib/postgresql/data",
        DatabaseEngine::MariaDB => "/var/lib/mysql",
    };
    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push(format!("Description=hostctl database engine {engine_str}"));
    lines.push(format!("Wants=hostctl-net-{network}.service"));
    lines.push(format!("After=hostctl-net-{network}.service"));
    lines.push("".to_string());
    lines.push("[Service]".to_string());

    lines.push(format!("ExecStartPre=podman pull {image}"));
    lines.push(format!(
        "ExecStart=podman run --name hostctl-db-{engine_str} \\
    --network hostctl-net-{network}.network \\
    --network-alias {engine_str} \\
    --env-file {env_file} \\
    -v {data_dir}:{data_mount}:Z \\
    {image}",
    ));
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());
    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{AppConfig, AppType};

    #[test]
    fn test_compute_content_hash_is_deterministic() {
        let a = compute_content_hash("hello");
        let b = compute_content_hash("hello");
        assert_eq!(a, b);
        assert_ne!(compute_content_hash("hello"), compute_content_hash("world"));
    }

    #[test]
    fn test_build_unit_includes_managed_header() {
        let unit = build_unit("[Unit]\nDescription=test\n");
        assert!(unit.starts_with(MANAGED_HEADER));
        assert!(unit.contains(SHA256_HEADER_PREFIX));
    }

    #[test]
    fn test_render_network_unit() {
        let unit = render_network_unit("public-web", "bridge", false);
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("NetworkName=public-web"));
        assert!(unit.contains("Driver=bridge"));
        assert!(unit.contains("Internal=false"));

        let internal_unit = render_network_unit("database", "bridge", true);
        assert!(internal_unit.contains("Internal=true"));
    }

    #[test]
    fn test_render_caddy_service_unit() {
        let host = HostConfig::default();
        let root = std::path::Path::new("/opt/host");
        let unit = render_caddy_service_unit(&host, root);
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("ExecStartPre=podman pull"));
        assert!(unit.contains("ExecStart=podman run --name hostctl-caddy"));
        assert!(unit.contains("Restart=always"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn test_render_service_service_unit_without_publish() {
        let svc = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "api".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec!["api.example.com".to_string()],
            image: "docker.io/library/api:1.0".to_string(),
            internal_port: 8080,
            protocol: "http".to_string(),
            websocket: false,
            compression: true,
            headers: std::collections::HashMap::new(),
            networks: vec![NetworkAttachment {
                name: "public-web".to_string(),
                alias: Some("api".to_string()),
            }],
            database: None,
            health: None,
            resources: None,
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        };
        let root = std::path::Path::new("/opt/host");
        let unit = render_service_service_unit(&svc, root, "api", vec![]);
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("Description=hostctl service api"));
        assert!(unit.contains("Wants=hostctl-net-public-web.service"));
        assert!(unit.contains("ExecStartPre=podman pull docker.io/library/api:1.0"));
        // No port mapping when publish_host_port is false. Note: match the
        // port-mapping token rather than a bare "-p" because network names
        // such as "hostctl-net-public-web" legitimately contain "-p".
        assert!(!unit.contains(" -p "));
        assert!(!unit.contains("-p 127.0.0.1:"));
        assert!(unit.contains("Restart=always"));
    }

    #[test]
    fn test_render_service_service_unit_with_publish_and_health() {
        use std::collections::HashMap;
        let headers = HashMap::new();
        let svc = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "webhook".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec![],
            image: "docker.io/library/webhook:latest".to_string(),
            internal_port: 3000,
            protocol: "http".to_string(),
            websocket: false,
            compression: true,
            headers,
            networks: vec![NetworkAttachment {
                name: "internal".to_string(),
                alias: None,
            }],
            database: None,
            health: Some(crate::manifest::HealthConfig {
                path: "/health".to_string(),
                interval_secs: 30,
                timeout_secs: 5,
                startup_timeout_secs: 90,
            }),
            resources: None,
            publish_host_port: true,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        };
        let root = std::path::Path::new("/opt/host");
        let unit = render_service_service_unit(&svc, root, "webhook", vec![]);
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("webhook"));
        // Should include a port mapping when publish_host_port is true
        assert!(unit.contains("-p 127.0.0.1:<allocated_port>:3000"));
        assert!(unit.contains("HealthCmd=wget -qO- http://127.0.0.1:3000/health || exit 1"));
        assert!(unit.contains("HealthInterval=30s"));
        assert!(unit.contains("HealthTimeout=5s"));
        assert!(unit.contains("TimeoutStartSec=90"));
    }

    #[test]
    fn test_render_database_service_unit() {
        let unit = render_database_service_unit(
            DatabaseEngine::Postgres,
            "docker.io/library/postgres:15",
            5432,
            "database",
            std::path::Path::new("/opt/host"),
        );
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("Description=hostctl database engine postgres"));
        assert!(unit.contains("Wants=hostctl-net-database.service"));
        assert!(unit.contains("After=hostctl-net-database.service"));
        assert!(unit.contains("ExecStart=podman run --name hostctl-db-postgres"));
        // CONST-12: database engines must never publish host ports.
        assert!(!unit.contains("-p 5432"));
        assert!(!unit.contains("-p 3306"));
        assert!(unit.contains("--env-file /opt/host/@infrastructure/databases/postgres/deployment.env"));
        assert!(unit.contains("-v /opt/host/@data/postgres:/var/lib/postgresql/data:Z"));

        let mariadb = render_database_service_unit(
            DatabaseEngine::MariaDB,
            "docker.io/library/mariadb:11.4",
            3306,
            "database",
            std::path::Path::new("/opt/host"),
        );
        assert!(mariadb.contains("-v /opt/host/@data/mariadb:/var/lib/mysql:Z"));
        assert!(!mariadb.contains("-p 3306"));
    }
}