//! Golden-file snapshot tests for runtime-agnostic systemd units
//!
//! Tests that verify deterministic output for both Podman (default) and Docker runtimes.
//! Run with: cargo test --test snapshots

use hostctl::core::config::HostConfig;
use hostctl::manifest::{
    AppConfig, AppType, DatabaseEngine, HealthConfig, NetworkAttachment,
    ResourceLimits, WebServiceManifest,
};
use hostctl::runtime::Runtime;
use hostctl::units::renderer::{render_network_unit, render_caddy_service_unit, render_service_service_unit, render_database_service_unit};
use std::path::Path;
use std::fs;

fn assert_contains_content_hash(output: &str) -> String {
    // Extract the SHA256 hash from the output
    let lines: Vec<&str> = output.lines().collect();
    for line in &lines {
        if line.starts_with("# hostctl-sha256:") {
            return line.trim_start_matches("# hostctl-sha256: ").to_string();
        }
    }
    panic!("Output does not contain SHA256 hash header");
}

// ============================================================================
// Network Unit Snapshot Tests
// ============================================================================

#[test]
fn snapshot_network_unit_podman() {
    let runtime = Runtime::podman();
    let unit = render_network_unit("public-web", "bridge", false, &runtime);
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("ExecStart=podman network create --driver bridge hostctl-net-public-web"));
    assert!(!unit.contains("--internal"));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_network_unit_podman_internal() {
    let runtime = Runtime::podman();
    let unit = render_network_unit("database", "bridge", true, &runtime);
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("--internal"));
    assert!(unit.contains("internal"));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_network_unit_docker() {
    let runtime = Runtime::docker();
    let unit = render_network_unit("public-web", "bridge", false, &runtime);
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("ExecStart=docker network create --driver bridge hostctl-net-public-web"));
    assert!(!unit.contains("--internal"));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_network_unit_docker_internal() {
    let runtime = Runtime::docker();
    let unit = render_network_unit("database", "bridge", true, &runtime);
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("--internal"));
    assert!(unit.contains("internal"));
    
    let _hash = assert_contains_content_hash(&unit);
}

// ============================================================================
// Caddy Service Unit Snapshot Tests
// ============================================================================

#[test]
fn snapshot_caddy_service_unit_podman() {
    let host = HostConfig::default();
    let root = Path::new("/opt/host");
    let unit = render_caddy_service_unit(&host, root, &Runtime::podman());
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("ExecStartPre=podman pull"));
    assert!(unit.contains("ExecStart=podman run --name hostctl-caddy"));
    assert!(unit.contains("Restart=always"));
    assert!(unit.contains("WantedBy=default.target"));
    
    // Podman-specific: no DOCKER_HOST env
    assert!(!unit.contains("DOCKER_HOST"));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_caddy_service_unit_docker() {
    let host = HostConfig::default();
    let root = Path::new("/opt/host");
    let unit = render_caddy_service_unit(&host, root, &Runtime::docker());
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("ExecStartPre=docker pull"));
    assert!(unit.contains("ExecStart=docker run --name hostctl-caddy"));
    assert!(unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
    
    let _hash = assert_contains_content_hash(&unit);
}

// ============================================================================
// Web Service Unit Snapshot Tests
// ============================================================================

fn create_test_service_manifest() -> WebServiceManifest {
    WebServiceManifest {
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
        resources: Some(ResourceLimits {
            memory: "192m".to_string(),
            cpus: 0.5,
        }),
        publish_host_port: false,
        publish_bind: "127.0.0.1".to_string(),
        env_file: "deployment.env".to_string(),
    }
}

fn create_test_service_with_health_manifest() -> WebServiceManifest {
    WebServiceManifest {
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
        headers: std::collections::HashMap::new(),
        networks: vec![NetworkAttachment {
            name: "internal".to_string(),
            alias: None,
        }],
        database: None,
        health: Some(HealthConfig {
            path: "/health".to_string(),
            interval_secs: 30,
            timeout_secs: 5,
            startup_timeout_secs: 90,
        }),
        resources: None,
        publish_host_port: true,
        publish_bind: "127.0.0.1".to_string(),
        env_file: "deployment.env".to_string(),
    }
}

#[test]
fn snapshot_service_unit_podman_without_publish() {
    let svc = create_test_service_manifest();
    let root = Path::new("/opt/host");
    let unit = render_service_service_unit(&svc, root, "api", vec![], &Runtime::podman());
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("Description=hostctl service api"));
    assert!(unit.contains("Wants=hostctl-net-public-web.service"));
    assert!(unit.contains("ExecStartPre=podman pull docker.io/library/api:1.0"));
    assert!(unit.contains("ExecStart=podman run --name hostctl-svc-api"));
    
    // No port mapping when publish_host_port is false
    assert!(!unit.contains(" -p "));
    assert!(!unit.contains("-p 127.0.0.1:"));
    
    // No Quadlet directives
    assert!(!unit.contains("PodmanArgs="));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_service_unit_podman_with_publish_and_health() {
    let svc = create_test_service_with_health_manifest();
    let root = Path::new("/opt/host");
    let unit = render_service_service_unit(&svc, root, "webhook", vec![], &Runtime::podman());
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    
    // Should include port mapping when publish_host_port is true
    assert!(unit.contains("-p 127.0.0.1:<allocated_port>:3000"));
    
    // Health check flags
    assert!(unit.contains("--health-cmd \"wget -qO- http://127.0.0.1:3000/health || exit 1\""));
    assert!(unit.contains("--health-interval 30s"));
    assert!(unit.contains("--health-timeout 5s"));
    assert!(unit.contains("TimeoutStartSec=90"));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_service_unit_docker_runtime() {
    let svc = create_test_service_manifest();
    let root = Path::new("/opt/host");
    let unit = render_service_service_unit(&svc, root, "api", vec![], &Runtime::docker());
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
    assert!(unit.contains("ExecStartPre=docker pull docker.io/library/api:1.0"));
    assert!(unit.contains("ExecStart=docker run --name hostctl-svc-api"));
    
    // Docker runtime, not podman
    assert!(!unit.contains("podman"));
    
    let _hash = assert_contains_content_hash(&unit);
}

// ============================================================================
// Database Service Unit Snapshot Tests
// ============================================================================

#[test]
fn snapshot_database_service_unit_podman() {
    let unit = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("Description=hostctl database engine postgres"));
    assert!(unit.contains("Wants=hostctl-net-database.service"));
    assert!(unit.contains("After=hostctl-net-database.service"));
    assert!(unit.contains("ExecStart=podman run --name hostctl-db-postgres"));
    assert!(unit.contains("--network hostctl-net-database"));
    assert!(unit.contains("-v /opt/host/@data/postgres:/var/lib/postgresql/data:Z"));
    
    // Databases must never publish host ports (CONST-12)
    assert!(!unit.contains(" -p "));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_database_service_unit_docker() {
    let unit = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::docker(),
    );
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("Description=hostctl database engine postgres"));
    assert!(unit.contains("Wants=hostctl-net-database.service"));
    assert!(unit.contains("After=hostctl-net-database.service"));
    assert!(unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
    assert!(unit.contains("ExecStart=docker run --name hostctl-db-postgres"));
    assert!(unit.contains("--network hostctl-net-database"));
    assert!(unit.contains("-v /opt/host/@data/postgres:/var/lib/postgresql/data:Z"));
    
    // Databases must never publish host ports (CONST-12)
    assert!(!unit.contains(" -p "));
    
    let _hash = assert_contains_content_hash(&unit);
}

#[test]
fn snapshot_database_service_unit_mariadb_podman() {
    let unit = render_database_service_unit(
        DatabaseEngine::MariaDB,
        "docker.io/library/mariadb:11.4",
        3306,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    
    assert!(unit.starts_with("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("# hostctl-sha256:"));
    assert!(unit.contains("Description=hostctl database engine mariadb"));
    assert!(unit.contains("ExecStart=podman run --name hostctl-db-mariadb"));
    assert!(unit.contains("-v /opt/host/@data/mariadb:/var/lib/mysql:Z"));
    
    let _hash = assert_contains_content_hash(&unit);
}

// ============================================================================
// Determinism Tests
// ============================================================================

#[test]
fn test_determinism_network_unit_podman() {
    let runtime = Runtime::podman();
    let unit1 = render_network_unit("public-web", "bridge", false, &runtime);
    let unit2 = render_network_unit("public-web", "bridge", false, &runtime);
    assert_eq!(unit1, unit2, "Network unit output must be deterministic");
}

#[test]
fn test_determinism_network_unit_docker() {
    let runtime = Runtime::docker();
    let unit1 = render_network_unit("public-web", "bridge", false, &runtime);
    let unit2 = render_network_unit("public-web", "bridge", false, &runtime);
    assert_eq!(unit1, unit2, "Network unit output must be deterministic");
}

#[test]
fn test_determinism_service_unit() {
    let svc = create_test_service_manifest();
    let root = Path::new("/opt/host");
    
    let unit1_podman = render_service_service_unit(&svc, root, "api", vec![], &Runtime::podman());
    let unit2_podman = render_service_service_unit(&svc, root, "api", vec![], &Runtime::podman());
    assert_eq!(unit1_podman, unit2_podman, "Service unit (Podman) output must be deterministic");
    
    let unit1_docker = render_service_service_unit(&svc, root, "api", vec![], &Runtime::docker());
    let unit2_docker = render_service_service_unit(&svc, root, "api", vec![], &Runtime::docker());
    assert_eq!(unit1_docker, unit2_docker, "Service unit (Docker) output must be deterministic");
}

#[test]
fn test_determinism_caddy_unit() {
    let host = HostConfig::default();
    let root = Path::new("/opt/host");
    
    let unit1_podman = render_caddy_service_unit(&host, root, &Runtime::podman());
    let unit2_podman = render_caddy_service_unit(&host, root, &Runtime::podman());
    assert_eq!(unit1_podman, unit2_podman, "Caddy unit (Podman) output must be deterministic");
    
    let unit1_docker = render_caddy_service_unit(&host, root, &Runtime::docker());
    let unit2_docker = render_caddy_service_unit(&host, root, &Runtime::docker());
    assert_eq!(unit1_docker, unit2_docker, "Caddy unit (Docker) output must be deterministic");
}

#[test]
fn test_determinism_database_unit() {
    let unit1 = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    let unit2 = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    assert_eq!(unit1, unit2, "Database unit output must be deterministic");
}

// ============================================================================
// Golden File Generation Tests
// ============================================================================
// To generate golden files, run: IGNORE_GOLDEN_FILES=0 cargo test --test snapshots generate_golden_files

#[test]
fn generate_golden_files() {
    // Skip generation if IGNORE_GOLDEN_FILES is set (CI mode)
    if std::env::var("IGNORE_GOLDEN_FILES").is_ok() {
        eprintln!("Skipping golden file generation (IGNORE_GOLDEN_FILES is set)");
        return;
    }

    let golden_dir = Path::new("tests/golden");
    let podman_dir = golden_dir.join("podman");
    let docker_dir = golden_dir.join("docker");
    
    fs::create_dir_all(&podman_dir).expect("Failed to create podman golden dir");
    fs::create_dir_all(&docker_dir).expect("Failed to create docker golden dir");
    
    // Generate network units
    let network_podman = render_network_unit("public-web", "bridge", false, &Runtime::podman());
    fs::write(podman_dir.join("network-public-web.service"), &network_podman).expect("Failed to write network golden file");
    
    let network_docker = render_network_unit("public-web", "bridge", false, &Runtime::docker());
    fs::write(docker_dir.join("network-public-web.service"), &network_docker).expect("Failed to write network golden file");
    
    let network_internal_podman = render_network_unit("database", "bridge", true, &Runtime::podman());
    fs::write(podman_dir.join("network-database.service"), &network_internal_podman).expect("Failed to write network golden file");
    
    let network_internal_docker = render_network_unit("database", "bridge", true, &Runtime::docker());
    fs::write(docker_dir.join("network-database.service"), &network_internal_docker).expect("Failed to write network golden file");
    
    // Generate Caddy service units
    let host = HostConfig::default();
    let caddy_podman = render_caddy_service_unit(&host, Path::new("/opt/host"), &Runtime::podman());
    fs::write(podman_dir.join("hostctl-caddy.service"), &caddy_podman).expect("Failed to write caddy golden file");
    
    let caddy_docker = render_caddy_service_unit(&host, Path::new("/opt/host"), &Runtime::docker());
    fs::write(docker_dir.join("hostctl-caddy.service"), &caddy_docker).expect("Failed to write caddy golden file");
    
    // Generate service units
    let svc = create_test_service_manifest();
    let service_podman = render_service_service_unit(&svc, Path::new("/opt/host"), "api", vec![], &Runtime::podman());
    fs::write(podman_dir.join("hostctl-svc-api.service"), &service_podman).expect("Failed to write service golden file");
    
    let service_docker = render_service_service_unit(&svc, Path::new("/opt/host"), "api", vec![], &Runtime::docker());
    fs::write(docker_dir.join("hostctl-svc-api.service"), &service_docker).expect("Failed to write service golden file");
    
    // Generate database units
    let db_podman = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    fs::write(podman_dir.join("hostctl-db-postgres.service"), &db_podman).expect("Failed to write db golden file");
    
    let db_docker = render_database_service_unit(
        DatabaseEngine::Postgres,
        "docker.io/library/postgres:17-alpine",
        5432,
        "database",
        Path::new("/opt/host"),
        &Runtime::docker(),
    );
    fs::write(docker_dir.join("hostctl-db-postgres.service"), &db_docker).expect("Failed to write db golden file");
    
    let db_mariadb_podman = render_database_service_unit(
        DatabaseEngine::MariaDB,
        "docker.io/library/mariadb:11.4",
        3306,
        "database",
        Path::new("/opt/host"),
        &Runtime::podman(),
    );
    fs::write(podman_dir.join("hostctl-db-mariadb.service"), &db_mariadb_podman).expect("Failed to write db golden file");
    
    println!("Golden files generated successfully");
}