//! Phase 1 manifest validation and JSON Schema parity tests.

use jsonschema::JSONSchema;
use serde_json::{json, Value};

use super::*;
use crate::core::config::HostConfig;
use crate::networking::ports::PortAllocations;

fn compile(schema_str: &str) -> JSONSchema {
    let schema: Value = serde_json::from_str(schema_str).unwrap();
    JSONSchema::compile(&schema).unwrap()
}

fn assert_schema_valid(schema_str: &str, instance: &Value) {
    let validator = compile(schema_str);
    if let Err(errors) = validator.validate(instance) {
        let messages: Vec<String> = errors.map(|e| e.to_string()).collect();
        panic!(
            "instance failed schema validation: {:?}\ninstance={}",
            messages,
            serde_json::to_string_pretty(instance).unwrap()
        );
    };
}

const HOST_SCHEMA: &str = include_str!("../../schemas/host.schema.json");
const STATIC_SCHEMA: &str = include_str!("../../schemas/static-app.schema.json");
const SERVICE_SCHEMA: &str = include_str!("../../schemas/web-service.schema.json");
const DATABASE_SCHEMA: &str = include_str!("../../schemas/database.schema.json");
const NETWORK_SCHEMA: &str = include_str!("../../schemas/network.schema.json");
const PORTS_SCHEMA: &str = include_str!("../../schemas/ports.schema.json");
const REGISTRY_SCHEMA: &str = include_str!("../../schemas/registry.schema.json");

fn static_sample() -> Value {
    json!({
        "schemaVersion": 1,
        "name": "app",
        "type": "static",
        "enabled": true,
        "domains": ["app.example.com", "www.app.example.com"],
        "wwwRedirect": "to-apex",
        "root": ".",
        "index": "index.html",
        "spa": true,
        "compression": true,
        "headers": {
            "X-Frame-Options": "SAMEORIGIN",
            "Referrer-Policy": "strict-origin-when-cross-origin"
        },
        "subpaths": [
            { "path": "/api/*", "service": "api", "stripPrefix": false, "websocket": true }
        ]
    })
}

fn service_sample() -> Value {
    json!({
        "schemaVersion": 1,
        "name": "api",
        "type": "service",
        "enabled": true,
        "domains": ["api.example.com"],
        "image": "ghcr.io/yourname/project-api:production",
        "internalPort": 3000,
        "protocol": "http",
        "websocket": true,
        "compression": true,
        "networks": [
            { "name": "public-web", "alias": "api" },
            { "name": "database" },
            { "name": "internal" }
        ],
        "database": { "engine": "postgres", "name": "api_db" },
        "health": { "path": "/health", "intervalSecs": 30, "timeoutSecs": 5, "startupTimeoutSecs": 90 },
        "resources": { "memory": "192m", "cpus": 0.5 },
        "publishHostPort": false,
        "envFile": "deployment.env"
    })
}

fn database_sample() -> Value {
    json!({
        "schemaVersion": 1,
        "name": "postgres",
        "type": "database",
        "engine": "postgres",
        "version": "17",
        "image": "docker.io/library/postgres:17-alpine",
        "enabled": true,
        "port": 5432,
        "network": "database",
        "storage": {
            "driver": "bind",
            "hostPath": "@data/postgres",
            "mount": "/var/lib/postgresql/data"
        },
        "resources": { "memory": "256m", "cpus": 0.4 },
        "settings": {
            "sharedBuffers": "96MB",
            "maxConnections": 20,
            "workMem": "2MB",
            "maintenanceWorkMem": "32MB"
        },
        "backup": {
            "enabled": true,
            "scheduleCron": "0 2 * * *",
            "retentionDays": 7,
            "externalHook": null
        }
    })
}

fn network_sample() -> Value {
    json!({
        "schemaVersion": 1,
        "name": "database",
        "driver": "bridge",
        "internal": true,
        "enabled": true
    })
}

#[test]
fn test_host_config_schema_parity() {
    let config = HostConfig::default();
    let value = serde_json::to_value(&config).unwrap();
    assert_schema_valid(HOST_SCHEMA, &value);
    assert_schema_valid(HOST_SCHEMA, &json!({
        "schemaVersion": 1,
        "acmeEmail": "admin@example.com"
    }));
    // Missing required ui fields must be rejected by both schema and serde.
    let bad_ui = json!({
        "schemaVersion": 1,
        "acmeEmail": "admin@example.com",
        "ui": { "enabled": true }
    });
    assert!(compile(HOST_SCHEMA).is_valid(&bad_ui) == false);
    assert!(serde_json::from_value::<HostConfig>(bad_ui).is_err());
}

#[test]
fn test_static_manifest_schema_parity() {
    let sample = static_sample();
    assert_schema_valid(STATIC_SCHEMA, &sample);
    let manifest: StaticAppManifest = serde_json::from_value(sample).unwrap();
    assert!(manifest.validate_syntax().is_ok());
    assert_schema_valid(STATIC_SCHEMA, &serde_json::to_value(&manifest).unwrap());

    // Invalid domain
    let mut bad = static_sample();
    bad["domains"] = json!(["not-a-domain"]);
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Header injection via braces (SPEC-01.R11)
    for injected in ["bad{value}", "bad}value", "bad;value", "line\nbreak"] {
        let mut bad = static_sample();
        bad["headers"] = json!({ "X-Test": injected });
        assert!(!compile(STATIC_SCHEMA).is_valid(&bad));
        let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
        let err = parsed.validate_syntax().unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    // Invalid header name
    let mut bad = static_sample();
    bad["headers"] = json!({ "Bad Header": "ok" });
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid root traversal
    let mut bad = static_sample();
    bad["root"] = json!("../etc");
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid index
    let mut bad = static_sample();
    bad["index"] = json!("index/evil.html");
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid subpath path / service name
    let mut bad = static_sample();
    bad["subpaths"] = json!([{ "path": "api", "service": "api" }]);
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    let mut bad = static_sample();
    bad["subpaths"] = json!([{ "path": "/api/*", "service": "Bad_Service" }]);
    let parsed: StaticAppManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);
}

#[test]
fn test_static_effective_domains_www_alias() {
    let mut manifest: StaticAppManifest = serde_json::from_value(static_sample()).unwrap();
    // "to-apex" with apex+www already declared: deduped to the same two domains.
    let mut domains = manifest.effective_domains();
    domains.sort();
    assert_eq!(domains, vec!["app.example.com", "www.app.example.com"]);

    manifest.domains = vec!["app.example.com".to_string()];
    manifest.www_redirect = WwwRedirect::ToWww;
    let mut domains = manifest.effective_domains();
    domains.sort();
    assert_eq!(domains, vec!["app.example.com", "www.app.example.com"]);

    manifest.www_redirect = WwwRedirect::ToApex;
    let mut domains = manifest.effective_domains();
    domains.sort();
    assert_eq!(domains, vec!["app.example.com", "www.app.example.com"]);

    manifest.www_redirect = WwwRedirect::None;
    assert_eq!(manifest.effective_domains(), vec!["app.example.com"]);
}

#[test]
fn test_service_manifest_schema_parity() {
    let sample = service_sample();
    assert_schema_valid(SERVICE_SCHEMA, &sample);
    let manifest: WebServiceManifest = serde_json::from_value(sample).unwrap();
    assert!(manifest.validate_syntax().is_ok());
    assert_schema_valid(
        SERVICE_SCHEMA,
        &serde_json::to_value(&manifest).unwrap(),
    );

    // Private service with empty domains is valid.
    let mut private = service_sample();
    private["domains"] = json!([]);
    private["networks"] = json!([{ "name": "internal" }]);
    private["database"] = Value::Null;
    let parsed: WebServiceManifest = serde_json::from_value(private).unwrap();
    assert!(parsed.validate_syntax().is_ok());

    // Invalid internal port
    let mut bad = service_sample();
    bad["internalPort"] = json!(0);
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Missing/empty networks
    let mut bad = service_sample();
    bad["networks"] = json!([]);
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid network name / alias
    let mut bad = service_sample();
    bad["networks"] = json!([{ "name": "Bad_Net" }]);
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    let mut bad = service_sample();
    bad["networks"] = json!([{ "name": "public-web", "alias": "Bad_Alias" }]);
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Resource bounds
    let mut bad = service_sample();
    bad["resources"] = json!({ "memory": "0m", "cpus": 0.5 });
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    let mut bad = service_sample();
    bad["resources"] = json!({ "memory": "192m", "cpus": 4.5 });
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Health bounds
    let mut bad = service_sample();
    bad["health"] = json!({ "path": "health" });
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    let mut bad = service_sample();
    bad["health"] = json!({ "path": "/health", "intervalSecs": 2 });
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid publishBind
    let mut bad = service_sample();
    bad["publishBind"] = json!("1.2.3.4");
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid envFile traversal
    let mut bad = service_sample();
    bad["envFile"] = json!("../secret.env");
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Header injection
    let mut bad = service_sample();
    bad["headers"] = json!({ "X-Test": "bad{value}" });
    let parsed: WebServiceManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Unknown network against reference validator
    let valid: WebServiceManifest = serde_json::from_value(service_sample()).unwrap();
    let networks = vec!["public-web".to_string(), "database".to_string()];
    assert!(valid.validate(&networks, &[DatabaseEngine::Postgres]).is_err());
    assert!(valid
        .validate(
            &["public-web".to_string(), "database".to_string(), "internal".to_string()],
            &[DatabaseEngine::Postgres]
        )
        .is_ok());
}

#[test]
fn test_database_manifest_schema_parity() {
    let sample = database_sample();
    assert_schema_valid(DATABASE_SCHEMA, &sample);
    let manifest: DatabaseEngineManifest = serde_json::from_value(sample).unwrap();
    assert!(manifest.validate_syntax().is_ok());
    assert_schema_valid(
        DATABASE_SCHEMA,
        &serde_json::to_value(&manifest).unwrap(),
    );

    // DB on public-web is forbidden (CONST-12 / SPEC-01.R19)
    let mut bad = database_sample();
    bad["network"] = json!("public-web");
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Invalid port
    let mut bad = database_sample();
    bad["port"] = json!("not-a-port");
    assert!(serde_json::from_value::<DatabaseEngineManifest>(bad).is_err());

    let mut bad = database_sample();
    bad["port"] = json!(1234);
    assert!(!compile(DATABASE_SCHEMA).is_valid(&bad));
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Resource bounds (DB CPU minimum is 0.1, unlike services 0.05)
    let mut bad = database_sample();
    bad["resources"]["cpus"] = json!(0.05);
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Settings patterns
    let mut bad = database_sample();
    bad["settings"]["sharedBuffers"] = json!("96mb");
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    let mut bad = database_sample();
    bad["settings"]["maxConnections"] = json!(2);
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Backup retention bounds
    let mut bad = database_sample();
    bad["backup"]["retentionDays"] = json!(0);
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Storage mount must be absolute
    let mut bad = database_sample();
    bad["storage"]["mount"] = json!("relative/data");
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);

    // Storage traversal rejected
    let mut bad = database_sample();
    bad["storage"]["hostPath"] = json!("@data/../etc");
    let parsed: DatabaseEngineManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate_syntax().unwrap_err().exit_code(), 2);
}

#[test]
fn test_network_and_ports_schema_parity() {
    let sample = network_sample();
    assert_schema_valid(NETWORK_SCHEMA, &sample);
    let manifest: NetworkManifest = serde_json::from_value(sample).unwrap();
    assert!(manifest.validate().is_ok());
    assert_schema_valid(NETWORK_SCHEMA, &serde_json::to_value(&manifest).unwrap());

    // Network names are capped at 32 chars (schema) and driver must be bridge.
    let mut bad = network_sample();
    bad["name"] = json!("a".repeat(33));
    let parsed: NetworkManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate().unwrap_err().exit_code(), 2);

    let mut bad = network_sample();
    bad["driver"] = json!("macvlan");
    let parsed: NetworkManifest = serde_json::from_value(bad).unwrap();
    assert_eq!(parsed.validate().unwrap_err().exit_code(), 2);

    let ports = PortAllocations::default();
    assert_schema_valid(PORTS_SCHEMA, &serde_json::to_value(&ports).unwrap());
    assert!(ports.validate().is_ok());

    let mut bad_ports = PortAllocations::default();
    bad_ports.allocations.insert("api".to_string(), 80);
    assert_eq!(bad_ports.validate().unwrap_err().exit_code(), 2);

    let mut bad_ports = PortAllocations::default();
    bad_ports.range_start = 32000;
    bad_ports.range_end = 31000;
    assert_eq!(bad_ports.validate().unwrap_err().exit_code(), 2);
}

#[test]
fn test_registry_schema_constant_compiles() {
    // Ensure the registry schema fixture referenced by the registry tests is
    // valid Draft 2020-12 JSON Schema.
    let _ = compile(REGISTRY_SCHEMA);
}
