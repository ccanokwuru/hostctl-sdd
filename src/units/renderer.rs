//! Runtime unit renderer - renders native systemd user units and network configs.
//!
//! Every generated unit carries the `# Managed by hostctl - DO NOT EDIT` marker
//! header plus a `# hostctl-sha256: <hex>` content hash (SPEC-03.R1).
//! Rendering is deterministic: identical inputs produce byte-identical output,
//! which enables golden-snapshot tests and minimal-restart diffing (SPEC-03.R3).
//! No file I/O is performed here; callers write files atomically via
//! `crate::core::fs::write_atomic` (CONST-11).
//!
//! Units are OCI runtime-agnostic: they invoke the configured runtime CLI
//! (`podman` for the default rootless Podman backend, `docker` for rootless
//! Docker) directly in `ExecStart`/`ExecStop` with explicit arguments
//! (`CONST-10`), so no runtime-specific Quadlet syntax is required.

use sha2::{Digest, Sha256};

use crate::core::config::HostConfig;
use crate::manifest::{DatabaseEngine, MailServerManifest, WebServiceManifest};
use crate::runtime::Runtime;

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

/// Namespaced runtime network name for a manifest network (`public-web` ->
/// `hostctl-net-public-web`). Used by both network and container units so the
/// name is identical across Podman and Docker.
pub fn runtime_network_name(name: &str) -> String {
    format!("hostctl-net-{name}")
}

/// Rootless Docker needs the user socket path; Podman rootless discovers its
/// socket automatically.
pub(crate) fn runtime_env_lines(runtime: &Runtime) -> Vec<String> {
    if runtime.is_docker() {
        vec!["Environment=DOCKER_HOST=unix://%t/docker.sock".to_string()]
    } else {
        Vec::new()
    }
}

/// --- Network unit (oneshot, runtime-agnostic) ---

/// Render a systemd `.service` unit that ensures a managed OCI bridge network
/// exists (SPEC-05). Works identically with `podman network create` and
/// `docker network create`.
pub fn render_network_unit(
    name: &str,
    driver: &str,
    internal: bool,
    runtime: &Runtime,
) -> String {
    let network = runtime_network_name(name);
    let binary = runtime.binary();
    let internal_arg = if internal { " --internal" } else { "" };
    let body = format!(
        "[Unit]\nDescription=hostctl managed network {name}\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStartPre=-{binary} network rm {network}\nExecStart={binary} network create --driver {driver}{internal_arg} {network}\n\n[Install]\nWantedBy=default.target"
    );
    build_unit(&body)
}

/// --- Caddy edge container as native systemd service ---

/// Render a native systemd service unit for the Caddy edge reverse proxy
/// (SPEC-03 section 2.2).
pub fn render_caddy_service_unit(
    host: &HostConfig,
    root: &std::path::Path,
    runtime: &Runtime,
) -> String {
    let caddy_image = &host.caddy_image;
    let acme_email = &host.acme_email;
    let memory = &host.caddy_memory_limit;
    let binary = runtime.binary();

    let statics_mount = format!("-v {}/@statics:/srv/sites:ro,Z", root.display());
    let caddyfile_mount = format!("-v {}/@config/Caddyfile:/etc/caddy/Caddyfile:ro,Z", root.display());
    let generated_mount = format!("-v {}/@config/generated:/etc/caddy/generated:ro,Z", root.display());
    let data_caddy_mount = format!("-v {}/@data/caddy:/data:Z", root.display());
    let caddy_config_mount = format!("-v {}/@data/caddy-config:/config:Z", root.display());

    let public_ui_host = if host.ui.public_exposure.enabled {
        " --add-host host.containers.internal:host-gateway"
    } else {
        ""
    };
    let run_cmd = format!(
        "{binary} run --name hostctl-caddy --network {} --network-alias caddy -p 80:80 -p 443:443 -p 443:443/udp -e ACME_EMAIL={acme_email}{public_ui_host} {statics_mount} {caddyfile_mount} {generated_mount} {data_caddy_mount} {caddy_config_mount} --memory {memory} {caddy_image}",
        runtime_network_name("public-web"),
    );

    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push("Description=hostctl Caddy reverse proxy".to_string());
    lines.push("Wants=hostctl-net-public-web.service".to_string());
    lines.push("After=hostctl-net-public-web.service".to_string());
    lines.push("".to_string());
    lines.push("[Service]".to_string());
    lines.extend(runtime_env_lines(runtime));
    lines.push(format!("ExecStartPre={binary} pull {caddy_image}"));
    lines.push(format!("ExecStart={run_cmd}"));
    lines.push(format!("ExecStop=-{binary} stop --time 10 hostctl-caddy"));
    lines.push(format!("ExecStopPost=-{binary} rm -f hostctl-caddy"));
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());
    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

/// --- Web service container as native systemd service ---

/// Render a native systemd service unit for a web service (SPEC-03 section 2.3).
pub fn render_service_service_unit(
    svc: &WebServiceManifest,
    root: &std::path::Path,
    service_name: &str,
    depends_on: Vec<&str>,
    runtime: &Runtime,
) -> String {
    let binary = runtime.binary();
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
    lines.extend(runtime_env_lines(runtime));

    let internal_port = svc.internal_port;

    // ExecStartPre: pull image before starting the container
    lines.push(format!("ExecStartPre={binary} pull {}", svc.image));

    // Build the runtime run command (runtime-agnostic flags only)
    let mut run_cmd = format!("{binary} run --name hostctl-svc-{service_name}");

    // Networks
    for net in &svc.networks {
        let alias = net.alias.as_deref().unwrap_or(service_name);
        run_cmd = format!(
            "{} --network {} --network-alias {}",
            run_cmd,
            runtime_network_name(&net.name),
            alias
        );
    }

    // Port mapping: only when publishHostPort is true
    if svc.publish_host_port {
        // Note: the reconcile engine substitutes the allocated port.
        run_cmd = format!(
            "{} -p {}:<allocated_port>:{}",
            run_cmd, svc.publish_bind, internal_port
        );
    }

    // Environment file passed to the container runtime itself
    run_cmd = format!(
        "{} --env-file {}/@web-services/{}/{}",
        run_cmd,
        root.display(),
        service_name,
        svc.env_file
    );

    // Resources
    let memory = svc.resources.as_ref().map(|r| r.memory.as_str()).unwrap_or("192m");
    let cpus = svc.resources.as_ref().map(|r| r.cpus).unwrap_or(0.5);
    run_cmd = format!("{} --memory {} --cpus {}", run_cmd, memory, cpus);

    // Health check (native runtime flags supported by Podman and Docker)
    if let Some(health) = &svc.health {
        run_cmd = format!(
            "{} --health-cmd \"wget -qO- http://127.0.0.1:{}{} || exit 1\" --health-interval {}s --health-timeout {}s --health-start-period {}s",
            run_cmd,
            internal_port,
            health.path,
            health.interval_secs,
            health.timeout_secs,
            health.startup_timeout_secs
        );
    }

    // Image
    run_cmd = format!("{} {}", run_cmd, svc.image);
    lines.push(format!("ExecStart={run_cmd}"));
    lines.push(format!("ExecStop=-{binary} stop --time 10 hostctl-svc-{service_name}"));
    lines.push(format!("ExecStopPost=-{binary} rm -f hostctl-svc-{service_name}"));

    // Restart policy
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());

    // Startup timeout bound to health startup window
    if let Some(health) = &svc.health {
        lines.push(format!("TimeoutStartSec={}", health.startup_timeout_secs));
    }

    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

/// Render a database engine service unit as native systemd service.
pub fn render_database_service_unit(
    engine: DatabaseEngine,
    image: &str,
    _internal_port: u16,
    network: &str,
    root: &std::path::Path,
    runtime: &Runtime,
) -> String {
    let engine_str = engine.as_str();
    let binary = runtime.binary();
    let data_dir = match engine {
        DatabaseEngine::Postgres => "postgres",
        DatabaseEngine::MariaDB => "mariadb",
    };
    let data_mount_path = match engine {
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
    lines.extend(runtime_env_lines(runtime));

    lines.push(format!("ExecStartPre={binary} pull {image}"));
    lines.push(format!(
        "ExecStart={binary} run --name hostctl-db-{engine_str} --network {} --network-alias {engine_str} --env-file {}/@infrastructure/databases/{engine_str}/deployment.env -v {}/@data/{data_dir}:{data_mount_path}:Z --memory 256m {image}",
        runtime_network_name(network),
        root.display(),
        root.display(),
    ));
    lines.push(format!("ExecStop=-{binary} stop --time 30 hostctl-db-{engine_str}"));
    lines.push(format!("ExecStopPost=-{binary} rm -f hostctl-db-{engine_str}"));
    lines.push("Restart=always".to_string());
    lines.push("RestartSec=5".to_string());
    lines.push("".to_string());
    lines.push("[Install]".to_string());
    lines.push("WantedBy=default.target".to_string());

    build_unit(&lines.join("\n"))
}

/// Render a UwUMail Server container unit (`hostctl-mail-<name>.service`, SPEC-12).
pub fn render_mail_service_unit(
    mail: &MailServerManifest,
    root: &std::path::Path,
    runtime: &Runtime,
) -> String {
    let binary = runtime.binary();
    let name = &mail.base.name;
    let mut lines: Vec<String> = Vec::new();
    lines.push("[Unit]".to_string());
    lines.push(format!("Description=hostctl mail server {name}"));

    let mut wants: Vec<String> = Vec::new();
    let mut after: Vec<String> = Vec::new();
    for net in &mail.networks {
        wants.push(format!("hostctl-net-{net}.service"));
        after.push(format!("hostctl-net-{net}.service"));
    }
    if !wants.is_empty() {
        lines.push(format!("Wants={}", wants.join(" ")));
        lines.push(format!("After={}", after.join(" ")));
    }
    lines.push("".to_string());
    lines.push("[Service]".to_string());
    lines.extend(runtime_env_lines(runtime));
    lines.push(format!("ExecStartPre={binary} pull {}", mail.image));

    let mut run_cmd = format!("{binary} run --name hostctl-mail-{name}");
    for net in &mail.networks {
        run_cmd.push_str(&format!(
            " --network {} --network-alias {name}",
            runtime_network_name(net)
        ));
    }
    for port in [25u16, 587, 465, 993] {
        run_cmd.push_str(&format!(" -p 0.0.0.0:{port}:{port}"));
    }
    if mail.managesieve {
        run_cmd.push_str(" -p 0.0.0.0:4190:4190");
    }
    run_cmd.push_str(&format!(
        " --env-file {}/@infrastructure/mail/{name}/{}",
        root.display(),
        mail.env_file
    ));
    run_cmd.push_str(&format!(
        " -v {}/@infrastructure/mail/{name}/config.toml:/config/config.toml:ro,Z",
        root.display()
    ));
    run_cmd.push_str(&format!(
        " -v {}/@data/mail/{name}:/data:Z",
        root.display()
    ));
    run_cmd.push_str(
        " --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --sysctl net.ipv4.ip_unprivileged_port_start=0",
    );
    run_cmd.push_str(&format!(" --memory {} --cpus {}", mail.memory(), mail.cpus()));
    run_cmd.push_str(&format!(" {} --config /config/config.toml serve", mail.image));
    lines.push(format!("ExecStart={run_cmd}"));
    lines.push(format!("ExecStop=-{binary} stop --time 30 hostctl-mail-{name}"));
    lines.push(format!("ExecStopPost=-{binary} rm -f hostctl-mail-{name}"));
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
    use crate::manifest::{AppConfig, AppType, NetworkAttachment};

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
        let runtime = Runtime::podman();
        let unit = render_network_unit("public-web", "bridge", false, &runtime);
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("ExecStart=podman network create --driver bridge hostctl-net-public-web"));
        assert!(!unit.contains("--internal"));

        let internal_unit = render_network_unit("database", "bridge", true, &runtime);
        assert!(internal_unit.contains("--internal"));
    }

    #[test]
    fn test_render_caddy_service_unit() {
        let host = HostConfig::default();
        let root = std::path::Path::new("/opt/host");
        let unit = render_caddy_service_unit(&host, root, &Runtime::podman());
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
        let unit = render_service_service_unit(&svc, root, "api", vec![], &Runtime::podman());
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
        // Runtime flags, not Quadlet directives
        assert!(unit.contains("--env-file /opt/host/@web-services/api/deployment.env"));
        assert!(unit.contains("--memory 192m"));
        assert!(!unit.contains("PodmanArgs="));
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
        let unit = render_service_service_unit(&svc, root, "webhook", vec![], &Runtime::podman());
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("webhook"));
        // Should include a port mapping when publish_host_port is true
        assert!(unit.contains("-p 127.0.0.1:<allocated_port>:3000"));
        assert!(unit.contains("--health-cmd \"wget -qO- http://127.0.0.1:3000/health || exit 1\""));
        assert!(unit.contains("--health-interval 30s"));
        assert!(unit.contains("--health-timeout 5s"));
        assert!(unit.contains("TimeoutStartSec=90"));
    }

    #[test]
    fn test_render_service_unit_with_docker_runtime() {
        let svc = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "api".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec![],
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
        let unit = render_service_service_unit(&svc, root, "api", vec![], &Runtime::docker());
        assert!(unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
        assert!(unit.contains("ExecStartPre=docker pull docker.io/library/api:1.0"));
        assert!(unit.contains("ExecStart=docker run --name hostctl-svc-api"));
        assert!(!unit.contains("podman"));
    }

    #[test]
    fn test_render_database_service_unit() {
        let unit = render_database_service_unit(
            DatabaseEngine::Postgres,
            "docker.io/library/postgres:15",
            5432,
            "database",
            std::path::Path::new("/opt/host"),
            &Runtime::podman(),
        );
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("Description=hostctl database engine postgres"));
        assert!(unit.contains("Wants=hostctl-net-database.service"));
        assert!(unit.contains("After=hostctl-net-database.service"));
        assert!(unit.contains("ExecStart=podman run --name hostctl-db-postgres"));
        assert!(unit.contains("--network hostctl-net-database"));
        assert!(unit.contains("-v /opt/host/@data/postgres:/var/lib/postgresql/data:Z"));
        // Databases must never publish host ports (CONST-12)
        assert!(!unit.contains(" -p "));
    }
}
