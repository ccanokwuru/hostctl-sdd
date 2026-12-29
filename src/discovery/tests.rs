//! Phase 1 discovery, conflict validation, and registry tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::core::config::{save_host_config, HostConfig};
use crate::core::errors::HostctlError;
use crate::manifest::NetworkManifest;
use crate::networking::ports::{save_ports, PortAllocations};
use crate::registry::{
    build_registry_with_timestamp, load_registry, write_registry, DerivedRegistry,
};

fn setup_root() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("@config")).unwrap();
    save_host_config(root, &HostConfig::default()).unwrap();
    write_network(root, "public-web", false);
    write_network(root, "database", true);
    write_network(root, "internal", true);
    temp
}

fn write_json(root: &Path, rel: &str, value: &Value) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn write_network(root: &Path, name: &str, internal: bool) {
    let manifest = NetworkManifest {
        schema_version: 1,
        name: name.to_string(),
        driver: "bridge".to_string(),
        internal,
        enabled: true,
    };
    write_json(
        root,
        &format!("@networks/{}.json", name),
        &serde_json::to_value(manifest).unwrap(),
    );
}

fn static_manifest(name: &str, domains: &[&str]) -> Value {
    json!({
        "schemaVersion": 1,
        "name": name,
        "type": "static",
        "enabled": true,
        "domains": domains
    })
}

fn service_manifest(name: &str, domains: &[&str], networks: &[&str]) -> Value {
    json!({
        "schemaVersion": 1,
        "name": name,
        "type": "service",
        "enabled": true,
        "domains": domains,
        "image": format!("ghcr.io/example/{}:latest", name),
        "internalPort": 3000,
        "networks": networks.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>()
    })
}

fn database_manifest(name: &str, engine: &str, port: u16, network: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "name": name,
        "type": "database",
        "engine": engine,
        "version": "17",
        "image": format!("docker.io/library/{}:alpine", engine),
        "enabled": true,
        "port": port,
        "network": network,
        "storage": {
            "driver": "bind",
            "hostPath": format!("@data/{}", name),
            "mount": "/var/lib/data"
        }
    })
}

fn write_static(root: &Path, name: &str, manifest: &Value) {
    write_json(root, &format!("@statics/{}/app.json", name), manifest);
}

fn write_service(root: &Path, name: &str, manifest: &Value) {
    write_json(
        root,
        &format!("@web-services/{}/app.json", name),
        manifest,
    );
}

fn write_database(root: &Path, name: &str, manifest: &Value) {
    write_json(
        root,
        &format!("@infrastructure/databases/{}/app.json", name),
        manifest,
    );
}

fn mail_manifest(name: &str, hostname: &str, domains: &[&str]) -> Value {
    json!({
        "schemaVersion": 1,
        "name": name,
        "type": "mail",
        "engine": "uwumail",
        "enabled": true,
        "hostname": hostname,
        "domains": domains,
        "proxyPort": 8080,
        "networks": ["public-web"]
    })
}

fn write_mail(root: &Path, name: &str, manifest: &Value) {
    write_json(
        root,
        &format!("@infrastructure/mail/{}/app.json", name),
        manifest,
    );
}

fn full_fixture() -> TempDir {
    let temp = setup_root();
    let root = temp.path();
    write_database(root, "postgres", &database_manifest("postgres", "postgres", 5432, "database"));
    write_service(
        root,
        "api",
        &service_manifest(
            "api",
            &["api.example.com"],
            &["public-web", "database", "internal"],
        ),
    );
    let mut api = service_manifest(
        "api",
        &["api.example.com"],
        &["public-web", "database", "internal"],
    );
    api["database"] = json!({ "engine": "postgres", "name": "api_db" });
    write_service(root, "api", &api);

    let mut app = static_manifest("app", &["app.example.com"]);
    app["wwwRedirect"] = json!("to-apex");
    app["subpaths"] = json!([{ "path": "/api/*", "service": "api", "websocket": true }]);
    write_static(root, "app", &app);
    temp
}

#[test]
fn test_scan_valid_fixture_and_hidden_entries_ignored() {
    let temp = full_fixture();
    let root = temp.path();

    // Hidden + non-manifest entries must be ignored.
    write_json(root, "@statics/.hidden/app.json", &json!({ "invalid": true }));
    write_json(root, "@web-services/.hidden/app.json", &json!({ "invalid": true }));
    write_json(root, "@networks/.hidden.json", &json!({ "invalid": true }));
    fs::write(root.join("@networks/notes.txt"), "ignore me").unwrap();
    fs::create_dir_all(root.join("@statics/no-manifest")).unwrap();
    fs::create_dir_all(root.join("@web-services/no-manifest")).unwrap();

    let discovered = DiscoveryManager::scan(root).unwrap();
    assert_eq!(discovered.networks.len(), 3);
    assert_eq!(discovered.databases.len(), 1);
    assert_eq!(discovered.statics.len(), 1);
    assert_eq!(discovered.services.len(), 1);
    assert_eq!(discovered.statics[0].base.name, "app");
    assert_eq!(discovered.services[0].base.name, "api");

    validate_conflicts(&discovered, None).unwrap();

    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        None,
        "2026-12-10T15:00:00Z",
    )
    .unwrap();

    assert_eq!(registry.schema_version, 1);
    assert_eq!(registry.generated_at, "2026-12-10T15:00:00Z");
    assert_eq!(registry.networks.len(), 3);
    assert_eq!(
        registry.networks["public-web"].members,
        vec!["api".to_string(), "caddy".to_string()]
    );
    assert!(!registry.networks["public-web"].internal);
    assert!(registry.networks["database"].internal);
    assert_eq!(
        registry.networks["database"].members,
        vec!["api".to_string(), "postgres".to_string()]
    );
    assert_eq!(
        registry.networks["internal"].members,
        vec!["api".to_string()]
    );

    assert_eq!(registry.statics.len(), 1);
    assert_eq!(registry.statics[0].name, "app");
    assert_eq!(registry.statics[0].domains, vec!["app.example.com"]);
    assert_eq!(registry.statics[0].current_release, None);
    assert!(registry.statics[0].enabled);

    assert_eq!(registry.services.len(), 1);
    assert_eq!(registry.services[0].name, "api");
    assert_eq!(registry.services[0].host_port, None);
    assert_eq!(
        registry.services[0].networks,
        vec!["public-web", "database", "internal"]
    );

    assert_eq!(registry.databases.len(), 1);
    assert_eq!(registry.databases[0].engine, "postgres");
    assert_eq!(registry.databases[0].network, "database");
    assert_eq!(
        registry.databases[0].provisioned_dbs,
        vec!["api_db".to_string()]
    );

    // Registry output validates against registry.schema.json.
    let schema: Value = serde_json::from_str(include_str!("../../schemas/registry.schema.json"))
        .unwrap();
    let validator = jsonschema::Validator::new(&schema).unwrap();
    let registry_value = serde_json::to_value(&registry).unwrap();
    assert!(validator.validate(&registry_value).is_ok());

    write_registry(root, &registry).unwrap();
    let loaded = load_registry(root).unwrap();
    assert_eq!(loaded, registry);
}

#[test]
fn test_duplicate_domain_fails_with_exit_code_2() {
    let temp = full_fixture();
    let root = temp.path();
    write_static(
        root,
        "landing",
        &static_manifest("landing", &["app.example.com"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(matches!(err, HostctlError::ValidationError(_)));

    // Also collision between a static app and a web service.
    let temp2 = full_fixture();
    let root2 = temp2.path();
    write_service(
        root2,
        "other",
        &service_manifest("other", &["app.example.com"], &["public-web"]),
    );
    let err = discover_and_validate(root2).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_www_alias_domain_collision_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    let mut site = static_manifest("site", &["example.com"]);
    site["wwwRedirect"] = json!("to-www");
    write_static(root, "site", &site);
    write_service(
        root,
        "www-api",
        &service_manifest("www-api", &["www.example.com"], &["public-web"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_ui_public_exposure_domain_collision_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    let mut config = HostConfig::default();
    config.ui.public_exposure.domain = Some("panel.example.com".to_string());
    save_host_config(root, &config).unwrap();
    write_static(
        root,
        "panel-app",
        &static_manifest("panel-app", &["panel.example.com"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_missing_network_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    write_service(
        root,
        "api",
        &service_manifest("api", &["api.example.com"], &["missing-net"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_disabled_network_reference_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    write_json(
        root,
        "@networks/disabled-net.json",
        &serde_json::to_value(NetworkManifest {
            schema_version: 1,
            name: "disabled-net".to_string(),
            driver: "bridge".to_string(),
            internal: true,
            enabled: false,
        })
        .unwrap(),
    );
    write_service(
        root,
        "api",
        &service_manifest("api", &["api.example.com"], &["disabled-net"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_database_on_public_web_rejected_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    write_database(
        root,
        "postgres",
        &database_manifest("postgres", "postgres", 5432, "public-web"),
    );

    let err = DiscoveryManager::scan(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_database_on_non_internal_network_rejected_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    write_network(root, "external", false);
    write_database(
        root,
        "postgres",
        &database_manifest("postgres", "postgres", 5432, "external"),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_header_injection_braces_fail_exit_2() {
    for injected in ["x{evil}", "x}evil{", "x;evil"] {
        let temp = setup_root();
        let root = temp.path();
        let mut app = static_manifest("app", &["app.example.com"]);
        app["headers"] = json!({ "X-Test": injected });
        write_static(root, "app", &app);
        let err = discover_and_validate(root).unwrap_err();
        assert_eq!(err.exit_code(), 2);

        let temp2 = setup_root();
        let root2 = temp2.path();
        let mut svc = service_manifest("api", &["api.example.com"], &["public-web"]);
        svc["headers"] = json!({ "X-Test": injected });
        write_service(root2, "api", &svc);
        let err = discover_and_validate(root2).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }
}

#[test]
fn test_duplicate_resource_name_across_static_and_service_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    write_static(root, "app", &static_manifest("app", &["app.example.com"]));
    write_service(
        root,
        "app",
        &service_manifest("app", &["api.example.com"], &["public-web"]),
    );

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_subpath_service_must_be_enabled_and_on_public_web() {
    let temp = setup_root();
    let root = temp.path();
    let mut app = static_manifest("app", &["app.example.com"]);
    app["subpaths"] = json!([{ "path": "/api/*", "service": "api" }]);
    write_static(root, "app", &app);
    // Service exists but does NOT share public-web with Caddy.
    write_service(
        root,
        "api",
        &service_manifest("api", &["api.example.com"], &["internal"]),
    );
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Add public-web -> valid.
    write_service(
        root,
        "api",
        &service_manifest("api", &["api.example.com"], &["public-web", "internal"]),
    );
    assert!(discover_and_validate(root).is_ok());

    // Disabled service -> invalid again.
    let mut disabled = service_manifest("api", &["api.example.com"], &["public-web"]);
    disabled["enabled"] = json!(false);
    write_service(root, "api", &disabled);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Unknown service -> validation error.
    let mut unknown = static_manifest("app", &["app.example.com"]);
    unknown["subpaths"] = json!([{ "path": "/api/*", "service": "missing" }]);
    write_static(root, "app", &unknown);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_database_reference_rules() {
    // Service references DB but is missing the DB network membership.
    let temp = setup_root();
    let root = temp.path();
    write_database(
        root,
        "postgres",
        &database_manifest("postgres", "postgres", 5432, "database"),
    );
    let mut api = service_manifest("api", &["api.example.com"], &["public-web"]);
    api["database"] = json!({ "engine": "postgres", "name": "api_db" });
    write_service(root, "api", &api);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Missing engine manifest.
    let temp2 = setup_root();
    let root2 = temp2.path();
    let mut api2 = service_manifest("api", &["api.example.com"], &["public-web", "database"]);
    api2["database"] = json!({ "engine": "postgres", "name": "api_db" });
    write_service(root2, "api", &api2);
    let err = discover_and_validate(root2).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Disabled engine manifest.
    let temp3 = setup_root();
    let root3 = temp3.path();
    let mut db = database_manifest("postgres", "postgres", 5432, "database");
    db["enabled"] = json!(false);
    write_database(root3, "postgres", &db);
    let mut api3 = service_manifest("api", &["api.example.com"], &["public-web", "database"]);
    api3["database"] = json!({ "engine": "postgres", "name": "api_db" });
    write_service(root3, "api", &api3);
    let err = discover_and_validate(root3).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_host_port_duplicate_allocation_fails_exit_2() {
    let temp = setup_root();
    let root = temp.path();
    let mut a = service_manifest("worker-a", &[], &["internal"]);
    a["publishHostPort"] = json!(true);
    let mut b = service_manifest("worker-b", &[], &["internal"]);
    b["publishHostPort"] = json!(true);
    write_service(root, "worker-a", &a);
    write_service(root, "worker-b", &b);

    let mut allocations = BTreeMap::new();
    allocations.insert("worker-a".to_string(), 31000);
    allocations.insert("worker-b".to_string(), 31000);
    let ports = PortAllocations {
        allocations,
        ..PortAllocations::default()
    };
    save_ports(root, &ports).unwrap();

    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Unique ports pass and are reflected in the registry.
    let mut allocations = BTreeMap::new();
    allocations.insert("worker-a".to_string(), 31000);
    allocations.insert("worker-b".to_string(), 31001);
    let ports = PortAllocations {
        allocations,
        ..PortAllocations::default()
    };
    save_ports(root, &ports).unwrap();
    let (discovered, loaded_ports) = discover_and_validate(root).unwrap();
    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        loaded_ports.as_ref(),
        "2026-12-10T15:00:00Z",
    )
    .unwrap();
    let worker_a = registry
        .services
        .iter()
        .find(|s| s.name == "worker-a")
        .unwrap();
    assert_eq!(worker_a.host_port, Some(31000));
}

#[test]
fn test_mail_server_scan_registry_and_conflicts() {
    let temp = setup_root();
    let root = temp.path();
    let mail = mail_manifest("mail", "mail.example.com", &["example.com"]);
    write_mail(root, "mail", &mail);

    let (discovered, ports) = discover_and_validate(root).unwrap();
    assert_eq!(discovered.mail_servers.len(), 1);
    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        ports.as_ref(),
        "2026-12-29T00:00:00Z",
    )
    .unwrap();
    assert_eq!(registry.mail_servers.len(), 1);
    assert_eq!(registry.mail_servers[0].name, "mail");
    assert_eq!(registry.mail_servers[0].engine, "uwumail");
    assert_eq!(registry.mail_servers[0].hostname, "mail.example.com");
    assert_eq!(registry.mail_servers[0].proxy_port, 8080);
    assert_eq!(registry.mail_servers[0].networks, vec!["public-web"]);
    assert_eq!(
        registry.networks["public-web"].members,
        vec!["caddy".to_string(), "mail".to_string()]
    );
    let schema: Value =
        serde_json::from_str(include_str!("../../schemas/registry.schema.json")).unwrap();
    let validator = jsonschema::Validator::new(&schema).unwrap();
    assert!(validator.validate(&serde_json::to_value(&registry).unwrap()).is_ok());

    // Mail-derived route hostname collides with a web service domain.
    write_service(
        root,
        "api",
        &service_manifest("api", &["mta-sts.example.com"], &["public-web"]),
    );
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Missing network reference fails.
    fs::remove_dir_all(root.join("@web-services/api")).unwrap();
    let mut bad_net = mail.clone();
    bad_net["networks"] = json!(["missing-net"]);
    write_mail(root, "mail", &bad_net);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    write_mail(root, "mail", &mail);

    // A second enabled mail server violates the fixed-port uniqueness rule.
    let second = mail_manifest("mail2", "mail2.example.com", &["example.org"]);
    write_mail(root, "mail2", &second);
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // Disabling the second is allowed.
    let mut disabled = second.clone();
    disabled["enabled"] = json!(false);
    write_mail(root, "mail2", &disabled);
    assert!(discover_and_validate(root).is_ok());

    // Resource name collisions across mail and static apps fail.
    let mut conflicting = mail.clone();
    conflicting["name"] = json!("site");
    write_json(root, "@infrastructure/mail/site/app.json", &conflicting);
    write_static(root, "site", &static_manifest("site", &["site.example.com"]));
    let err = discover_and_validate(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_directory_name_must_match_manifest_name() {
    let temp = setup_root();
    let root = temp.path();
    write_static(
        root,
        "folder",
        &static_manifest("other-name", &["app.example.com"]),
    );
    let err = DiscoveryManager::scan(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_disabled_resources_are_listed_but_not_network_members() {
    let temp = setup_root();
    let root = temp.path();
    let mut app = static_manifest("app", &["app.example.com"]);
    app["enabled"] = json!(false);
    write_static(root, "app", &app);
    let mut api = service_manifest("api", &["api.example.com"], &["public-web"]);
    api["enabled"] = json!(false);
    write_service(root, "api", &api);

    let (discovered, ports) = discover_and_validate(root).unwrap();
    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        ports.as_ref(),
        "2026-12-10T15:00:00Z",
    )
    .unwrap();
    assert_eq!(registry.statics.len(), 1);
    assert!(!registry.statics[0].enabled);
    assert_eq!(registry.services.len(), 1);
    assert!(!registry.services[0].enabled);
    assert_eq!(
        registry.networks["public-web"].members,
        vec!["caddy".to_string()]
    );
}

#[cfg(unix)]
#[test]
fn test_current_release_symlink_is_resolved() {
    use std::os::unix::fs::symlink;

    let temp = full_fixture();
    let root = temp.path();
    let app_dir = root.join("@statics/app");
    let release = "20261210-150000-a1b2c3d";
    fs::create_dir_all(app_dir.join("releases").join(release)).unwrap();
    symlink(
        Path::new("releases").join(release),
        app_dir.join("current"),
    )
    .unwrap();

    let (discovered, ports) = discover_and_validate(root).unwrap();
    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        ports.as_ref(),
        "2026-12-10T15:00:00Z",
    )
    .unwrap();
    assert_eq!(
        registry.statics[0].current_release.as_deref(),
        Some(release)
    );
}

#[cfg(unix)]
#[test]
fn test_escaping_current_symlink_is_rejected() {
    use std::os::unix::fs::symlink;

    let temp = full_fixture();
    let root = temp.path();
    let app_dir = root.join("@statics/app");
    let outside = TempDir::new().unwrap();
    symlink(outside.path(), app_dir.join("current")).unwrap();

    let (discovered, ports) = discover_and_validate(root).unwrap();
    let err = build_registry_with_timestamp(
        root,
        &discovered,
        ports.as_ref(),
        "2026-12-10T15:00:00Z",
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn test_registry_has_no_stale_entries_after_rescan_removes_manifest() {
    let temp = full_fixture();
    let root = temp.path();
    let (discovered, ports) = discover_and_validate(root).unwrap();
    let registry = build_registry_with_timestamp(
        root,
        &discovered,
        ports.as_ref(),
        "2026-12-10T15:00:00Z",
    )
    .unwrap();
    write_registry(root, &registry).unwrap();

    fs::remove_dir_all(root.join("@statics/app")).unwrap();
    let (discovered2, ports2) = discover_and_validate(root).unwrap();
    let registry2 = build_registry_with_timestamp(
        root,
        &discovered2,
        ports2.as_ref(),
        "2026-12-10T15:01:00Z",
    )
    .unwrap();
    assert!(registry2.statics.is_empty());
    write_registry(root, &registry2).unwrap();
    let loaded: DerivedRegistry = load_registry(root).unwrap();
    assert!(loaded.statics.is_empty());
}
