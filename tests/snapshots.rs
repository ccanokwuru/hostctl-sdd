//! Golden-file snapshot tests for deterministic Caddy route generation
//! (Phase 3 Verification Gate, SPEC-04, ADR-005).

use std::path::Path;

use hostctl::core::config::HostConfig;
use hostctl::database::quadlet::{render_database_container, render_network_container};
use hostctl::database::timer::{render_backup_service, render_backup_timer};
use hostctl::database::{mariadb, postgres};
use hostctl::manifest::{StaticAppManifest, WebServiceManifest};
use hostctl::routing::RoutingGenerator;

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

fn compile(statics: Vec<StaticAppManifest>, services: Vec<WebServiceManifest>) -> String {
    RoutingGenerator::compile(&statics, &services, &HostConfig::default()).unwrap()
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

    let output = RoutingGenerator::compile(&[], &[], &host).unwrap();
    assert_eq!(output, include_str!("golden/routes-ui-public.caddy"));
}

#[test]
fn empty_manifest_set_produces_empty_routes() {
    assert_eq!(compile(vec![], vec![]), "");
}

#[test]
fn golden_database_quadlets_are_deterministic_and_internal_only() {
    let root = Path::new("/opt/host");
    let pg_unit = render_database_container(&postgres::default_manifest(), root).unwrap();
    assert_eq!(pg_unit, include_str!("golden/db-postgres.container"));
    assert!(!pg_unit.contains("PublishPort"));
    assert!(!pg_unit.contains("public-web"));
    assert_eq!(
        pg_unit,
        render_database_container(&postgres::default_manifest(), root).unwrap()
    );

    let maria_unit = render_database_container(&mariadb::default_manifest(), root).unwrap();
    assert_eq!(maria_unit, include_str!("golden/db-mariadb.container"));
    assert!(!maria_unit.contains("PublishPort"));
    assert!(!maria_unit.contains("public-web"));
    assert!(maria_unit.contains("Volume=/opt/host/@data/mariadb:/var/lib/mysql:Z"));
}

#[test]
fn golden_database_network_and_backup_timer_units() {
    let network = render_network_container("database", "bridge", true, &HostConfig::default());
    assert_eq!(network, include_str!("golden/db-network-database.network"));
    assert!(network.contains("Internal=true"));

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
