//! Golden-file snapshot tests for deterministic Caddy route generation
//! (Phase 3 Verification Gate, SPEC-04, ADR-005) and runtime-agnostic systemd
//! unit rendering for both Podman and Docker (SPEC-03, ADR-004, ADR-007).

use std::path::Path;

use hostctl::core::config::HostConfig;
use hostctl::database::units::{render_database_service_unit, render_network_unit};
use hostctl::database::timer::{render_backup_service, render_backup_timer};
use hostctl::database::{mariadb, postgres};
use hostctl::mail::render_mail_config;
use hostctl::manifest::{MailServerManifest, StaticAppManifest, WebServiceManifest};
use hostctl::routing::RoutingGenerator;
use hostctl::runtime::Runtime;
use hostctl::units::renderer::{
    render_caddy_service_unit, render_mail_service_unit, render_service_service_unit,
};

fn parse_static(value: serde_json::Value) -> StaticAppManifest {
    let manifest: StaticAppManifest = serde_json::from_value(value).unwrap();
    manifest.validate_syntax().unwrap();
    manifest
}

fn parse_service(value: serde_json::Value) -> WebServiceManifest {
    let manifest: WebServiceManifest = serde_json::from_value(value).unwrap();
    manifest.validate_syntax().unwrap();
    manifest
}

fn parse_mail(value: serde_json::Value) -> MailServerManifest {
    let manifest: MailServerManifest = serde_json::from_value(value).unwrap();
    manifest.validate_syntax().unwrap();
    manifest
}

fn compile(statics: Vec<StaticAppManifest>, services: Vec<WebServiceManifest>) -> String {
    RoutingGenerator::compile(&statics, &services, &[], &HostConfig::default()).unwrap()
}

#[test]
fn golden_spa_with_api_subpath() {
    let app = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "app",
        "type": "static",
        "enabled": true,
        "domains": ["app.example.com"],
        "spa": true,
        "subpaths": [
            { "path": "/api/*", "service": "api", "stripPrefix": false, "websocket": true }
        ]
    }));
    let api = parse_service(serde_json::json!({
        "schemaVersion": 1,
        "name": "api",
        "type": "service",
        "enabled": true,
        "domains": [],
        "image": "ghcr.io/example/api:1",
        "internalPort": 3000,
        "networks": [{ "name": "public-web", "alias": "api" }]
    }));

    let output = compile(vec![app], vec![api]);
    assert_eq!(output, include_str!("golden/routes-spa-subpath.caddy"));
}

#[test]
fn golden_www_redirect_to_apex() {
    let site = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "site",
        "type": "static",
        "enabled": true,
        "domains": ["example.com", "www.example.com"],
        "wwwRedirect": "to-apex",
        "root": "public"
    }));

    let output = compile(vec![site], vec![]);
    assert_eq!(output, include_str!("golden/routes-www-redirect.caddy"));
}

#[test]
fn golden_multi_domain_service_and_static() {
    let landing = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "landing",
        "type": "static",
        "enabled": true,
        "domains": ["example.com", "example.org"]
    }));
    let api = parse_service(serde_json::json!({
        "schemaVersion": 1,
        "name": "api",
        "type": "service",
        "enabled": true,
        "domains": ["api.example.com", "api.example.org"],
        "image": "ghcr.io/example/api:1",
        "internalPort": 8080,
        "compression": false,
        "headers": { "X-Content-Type-Options": "nosniff" },
        "networks": [{ "name": "public-web", "alias": "api-svc" }]
    }));

    // Supply manifests in reverse sorted order to prove deterministic sorting.
    let output = compile(vec![landing], vec![api]);
    assert_eq!(output, include_str!("golden/routes-multi-domain.caddy"));
}

#[test]
fn golden_private_and_disabled_resources_omitted() {
    let public = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "public-site",
        "type": "static",
        "enabled": true,
        "domains": ["public.example.com"]
    }));
    let disabled = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "off",
        "type": "static",
        "enabled": false,
        "domains": ["off.example.com"]
    }));
    let private = parse_service(serde_json::json!({
        "schemaVersion": 1,
        "name": "worker",
        "type": "service",
        "enabled": true,
        "domains": [],
        "image": "ghcr.io/example/worker:1",
        "internalPort": 4000,
        "networks": [{ "name": "public-web", "alias": "worker" }]
    }));

    let output = compile(vec![disabled, public], vec![private]);
    assert_eq!(output, include_str!("golden/routes-private-omission.caddy"));
}

#[test]
fn golden_public_ui_admin_block() {
    let mut host = HostConfig::default();
    host.ui.enabled = true;
    host.ui.listen = "127.0.0.1:9090".to_string();
    host.ui.public_exposure.enabled = true;
    host.ui.public_exposure.domain = Some("panel.example.com".to_string());
    host.ui.public_exposure.allowed_cidrs =
        vec!["10.0.0.0/8".to_string(), "192.168.0.0/16".to_string()];
    host.validate().unwrap();

    let output = RoutingGenerator::compile(&[], &[], &[], &host).unwrap();
    assert_eq!(output, include_str!("golden/routes-ui-public.caddy"));
}

#[test]
fn golden_mail_routes_and_uwumail_config() {
    let mail = parse_mail(serde_json::json!({
        "schemaVersion": 1,
        "name": "mail",
        "type": "mail",
        "engine": "uwumail",
        "enabled": true,
        "hostname": "mail.example.com",
        "domains": ["example.org", "example.com"]
    }));
    let output = RoutingGenerator::compile(
        &[],
        &[],
        &[mail.clone()],
        &HostConfig::default(),
    )
    .unwrap();
    assert_eq!(output, include_str!("golden/routes-mail.caddy"));

    let config = render_mail_config(&mail, &HostConfig::default());
    assert_eq!(config, include_str!("golden/mail-uwumail.toml"));

    let mut staging_host = HostConfig::default();
    staging_host.acme_staging = true;
    let staging = render_mail_config(&mail, &staging_host);
    assert!(staging.contains(
        "acme_directory = \"https://acme-staging-v02.api.letsencrypt.org/directory\""
    ));

    let root = Path::new("/opt/host");
    let podman = Runtime::podman();
    let unit = render_mail_service_unit(&mail, root, &podman);
    assert_eq!(unit, render_mail_service_unit(&mail, root, &podman));
    assert!(unit.contains("ExecStart=podman run --name hostctl-mail-mail"));
    assert!(unit.contains("--network hostctl-net-public-web --network-alias mail"));
    assert!(unit.contains("-p 0.0.0.0:25:25 -p 0.0.0.0:587:587 -p 0.0.0.0:465:465 -p 0.0.0.0:993:993 -p 0.0.0.0:4190:4190"));
    assert!(unit.contains("--memory 512m --cpus 0.5"));
    assert!(unit.contains("--read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --sysctl net.ipv4.ip_unprivileged_port_start=0"));
    assert!(unit.contains("-v /opt/host/@infrastructure/mail/mail/config.toml:/config/config.toml:ro,Z"));
    assert!(unit.contains("-v /opt/host/@data/mail/mail:/data:Z"));
    assert!(unit.contains("ghcr.io/minifyx/uwumail-server:latest --config /config/config.toml serve"));
    assert!(unit.contains("Wants=hostctl-net-public-web.service"));

    let docker_unit = render_mail_service_unit(&mail, root, &Runtime::docker());
    assert!(docker_unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
    assert!(docker_unit.contains("ExecStartPre=docker pull"));
    assert!(!docker_unit.contains("podman"));

    let mut no_sieve = mail.clone();
    no_sieve.managesieve = false;
    let no_sieve_unit = render_mail_service_unit(&no_sieve, root, &podman);
    assert!(!no_sieve_unit.contains("-p 0.0.0.0:4190:4190"));
    let no_sieve_config = render_mail_config(&no_sieve, &HostConfig::default());
    assert!(no_sieve_config.contains("managesieve = \"\""));
}

#[test]
fn empty_manifest_set_produces_empty_routes() {
    assert_eq!(compile(vec![], vec![]), "");
}

#[test]
fn golden_database_units_are_deterministic_and_internal_only() {
    let root = Path::new("/opt/host");
    let runtime = Runtime::podman();
    let pg_unit = render_database_service_unit(&postgres::default_manifest(), root, &runtime).unwrap();
    assert_eq!(pg_unit, include_str!("golden/db-postgres.service"));
    assert!(!pg_unit.contains("PublishPort"));
    assert!(!pg_unit.contains(" -p "));
    assert!(!pg_unit.contains("public-web"));
    assert_eq!(
        pg_unit,
        render_database_service_unit(&postgres::default_manifest(), root, &runtime).unwrap()
    );
    assert!(pg_unit.contains("ExecStart=podman run --name hostctl-db-postgres"));
    assert!(pg_unit.contains("Wants=hostctl-net-database.service"));

    let maria_unit =
        render_database_service_unit(&mariadb::default_manifest(), root, &runtime).unwrap();
    assert_eq!(maria_unit, include_str!("golden/db-mariadb.service"));
    assert!(!maria_unit.contains("PublishPort"));
    assert!(!maria_unit.contains(" -p "));
    assert!(!maria_unit.contains("public-web"));
    assert!(maria_unit.contains("-v /opt/host/@data/mariadb:/var/lib/mysql:Z"));
}

#[test]
fn golden_database_units_are_runtime_agnostic_for_docker() {
    let root = Path::new("/opt/host");
    let runtime = Runtime::docker();
    let pg_unit = render_database_service_unit(&postgres::default_manifest(), root, &runtime).unwrap();
    assert!(pg_unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
    assert!(pg_unit.contains("ExecStartPre=docker pull docker.io/library/postgres:17-alpine"));
    assert!(pg_unit.contains("ExecStart=docker run --name hostctl-db-postgres"));
    assert!(!pg_unit.contains("podman"));
}

#[test]
fn golden_database_network_and_backup_timer_units() {
    let network = render_network_unit("database", "bridge", true, &Runtime::podman());
    assert_eq!(network, include_str!("golden/db-network-database.service"));
    assert!(network.contains("--internal"));
    assert!(network.contains("ExecStart=podman network create --driver bridge --internal hostctl-net-database"));

    let manifest = postgres::default_manifest();
    let timer = render_backup_timer(&manifest).unwrap();
    assert_eq!(timer, include_str!("golden/db-backup-postgres.timer"));
    let service = render_backup_service(&manifest, "/usr/local/bin/hostctl");
    assert_eq!(
        service,
        include_str!("golden/db-backup-postgres.service")
    );
}

#[test]
fn golden_runtime_units_for_podman_and_docker() {
    let root = Path::new("/opt/host");
    let host = HostConfig::default();
    let svc = parse_service(serde_json::json!({
        "schemaVersion": 1,
        "name": "api",
        "type": "service",
        "enabled": true,
        "domains": [],
        "image": "ghcr.io/example/api:1",
        "internalPort": 3000,
        "networks": [{ "name": "public-web", "alias": "api" }]
    }));

    let podman = Runtime::podman();
    assert_eq!(
        render_caddy_service_unit(&host, root, &podman),
        include_str!("golden/runtime-podman-caddy.service")
    );
    assert_eq!(
        render_service_service_unit(&svc, root, "api", vec![], &podman),
        include_str!("golden/runtime-podman-service-api.service")
    );

    let docker = Runtime::docker();
    assert_eq!(
        render_caddy_service_unit(&host, root, &docker),
        include_str!("golden/runtime-docker-caddy.service")
    );
    assert_eq!(
        render_service_service_unit(&svc, root, "api", vec![], &docker),
        include_str!("golden/runtime-docker-service-api.service")
    );
    assert_eq!(
        render_network_unit("database", "bridge", true, &docker),
        include_str!("golden/runtime-docker-network-database.service")
    );
    assert_eq!(
        render_database_service_unit(&postgres::default_manifest(), root, &docker).unwrap(),
        include_str!("golden/runtime-docker-db-postgres.service")
    );
}

#[test]
fn golden_output_is_deterministic_regardless_of_input_order() {
    let app_a = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "a-app",
        "type": "static",
        "enabled": true,
        "domains": ["a.example.com"]
    }));
    let app_b = parse_static(serde_json::json!({
        "schemaVersion": 1,
        "name": "b-app",
        "type": "static",
        "enabled": true,
        "domains": ["b.example.com"]
    }));
    let svc = parse_service(serde_json::json!({
        "schemaVersion": 1,
        "name": "c-api",
        "type": "service",
        "enabled": true,
        "domains": ["c.example.com"],
        "image": "ghcr.io/example/api:1",
        "internalPort": 3000,
        "networks": [{ "name": "public-web", "alias": "c-api" }]
    }));

    let first = compile(vec![app_b.clone(), app_a.clone()], vec![svc.clone()]);
    let second = compile(vec![app_a, app_b], vec![svc]);
    assert_eq!(first, second);
    let a_pos = first.find("a.example.com {").unwrap();
    let b_pos = first.find("b.example.com {").unwrap();
    let c_pos = first.find("c.example.com {").unwrap();
    assert!(a_pos < b_pos && b_pos < c_pos);
}
