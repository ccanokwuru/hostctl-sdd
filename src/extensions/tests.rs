//! Extension discovery and `ext apply` tests (SPEC-13).

use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::core::config::{save_host_config, HostConfig};
use crate::discovery::DiscoveryManager;
use crate::registry::{build_registry_with_timestamp, registry_path};
use crate::manifest::NetworkManifest;

fn setup_root() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("@config")).unwrap();
    save_host_config(root, &HostConfig::default()).unwrap();
    write_network(root, "public-web", false);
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

fn extension_json(name: &str, enabled: bool) -> Value {
    json!({
        "schemaVersion": 1,
        "name": name,
        "version": "1.2.3",
        "description": "Test template",
        "enabled": enabled,
        "kind": "service-template",
        "service": {
            "image": "docker.io/example/app:1",
            "internalPort": 3000,
            "websocket": true,
            "networks": ["public-web"],
            "health": { "path": "/healthz" },
            "resources": { "memory": "128m", "cpus": 0.25 }
        }
    })
}

fn write_extension(root: &Path, name: &str, enabled: bool) {
    write_json(
        root,
        &format!("@extensions/{}/extension.json", name),
        &extension_json(name, enabled),
    );
}

#[test]
fn extension_scan_lists_enabled_and_disabled_and_validates_directory_name() {
    let temp = setup_root();
    let root = temp.path();
    write_extension(root, "beta", false);
    write_extension(root, "alpha", true);
    // Hidden and incomplete directories are ignored.
    write_json(root, "@extensions/.hidden/extension.json", &json!({ "bad": true }));
    fs::create_dir_all(root.join("@extensions/empty")).unwrap();

    let discovered = DiscoveryManager::scan(root).unwrap();
    assert_eq!(discovered.extensions.len(), 2);
    assert_eq!(discovered.extensions[0].name, "alpha");
    assert!(discovered.extensions[0].enabled);
    assert_eq!(discovered.extensions[1].name, "beta");
    assert!(!discovered.extensions[1].enabled);

    let registry =
        build_registry_with_timestamp(root, &discovered, None, "2026-12-29T00:00:00Z").unwrap();
    assert_eq!(registry.extensions.len(), 2);
    assert_eq!(registry.extensions[0].version, "1.2.3");
    assert_eq!(registry.extensions[0].kind, "service-template");

    // Directory name must match manifest.name (SPEC-13.R1).
    write_json(root, "@extensions/wrong/extension.json", &extension_json("other", true));
    let err = DiscoveryManager::scan(root).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn ext_apply_materializes_normal_service_manifest() {
    let temp = setup_root();
    let root = temp.path();
    write_extension(root, "demo", true);

    let result = apply_extension(
        root,
        "demo",
        "demo-app",
        vec!["demo.example.com".to_string()],
        None,
        false,
    )
    .unwrap();
    assert_eq!(result.name, "demo-app");
    assert_eq!(result.extension, "demo");
    assert_eq!(result.image, "docker.io/example/app:1");
    assert_eq!(result.internal_port, 3000);
    assert!(!result.dry_run);

    let manifest_path = root.join("@web-services/demo-app/app.json");
    let manifest: crate::manifest::WebServiceManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest.validate_syntax().unwrap();
    assert_eq!(manifest.base.app_type, crate::manifest::AppType::Service);
    assert_eq!(manifest.domains, vec!["demo.example.com"]);
    assert!(manifest.websocket);
    assert_eq!(manifest.health.as_ref().unwrap().path, "/healthz");
    assert_eq!(manifest.resources.as_ref().unwrap().memory, "128m");

    // Env file is created with an empty body.
    let env_path = root.join("@web-services/demo-app/deployment.env");
    assert!(env_path.is_file());
    assert_eq!(fs::read(&env_path).unwrap(), b"");

    // The materialized service is discovered and becomes a registry service.
    let discovered = DiscoveryManager::scan(root).unwrap();
    assert_eq!(discovered.services.len(), 1);
    assert_eq!(discovered.services[0].base.name, "demo-app");
    let registry =
        build_registry_with_timestamp(root, &discovered, None, "2026-12-29T00:00:00Z").unwrap();
    assert_eq!(registry.services.len(), 1);
    assert!(!registry_path(root).exists());
}

#[test]
fn ext_apply_image_override_and_dry_run_do_not_write() {
    let temp = setup_root();
    let root = temp.path();
    write_extension(root, "demo", true);

    let result = apply_extension(
        root,
        "demo",
        "dry-app",
        Vec::new(),
        Some("docker.io/example/app:custom"),
        true,
    )
    .unwrap();
    assert!(result.dry_run);
    assert_eq!(result.image, "docker.io/example/app:custom");
    assert!(result.domains.is_empty());
    assert!(!root.join("@web-services/dry-app").exists());

    // Disabled extensions cannot be applied.
    write_extension(root, "off", false);
    let err = apply_extension(root, "off", "off-app", Vec::new(), None, true).unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn ext_apply_rejects_collisions_and_missing_networks_without_writes() {
    let temp = setup_root();
    let root = temp.path();
    write_extension(root, "demo", true);

    // Existing static with the same app name.
    write_json(
        root,
        "@statics/site/app.json",
        &json!({
            "schemaVersion": 1,
            "name": "site",
            "type": "static",
            "enabled": true,
            "domains": ["site.example.com"]
        }),
    );

    let err = apply_extension(root, "demo", "site", Vec::new(), None, false).unwrap_err();
    assert_eq!(err.exit_code(), 1);
    assert!(!root.join("@web-services/site").exists());

    // Domain collision with existing static.
    let err = apply_extension(
        root,
        "demo",
        "other",
        vec!["site.example.com".to_string()],
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(!root.join("@web-services/other").exists());

    // Missing network reference fails conflict validation before writing.
    let mut bad = extension_json("badnet", true);
    bad["service"]["networks"] = json!(["missing-net"]);
    write_json(root, "@extensions/badnet/extension.json", &bad);
    let err = apply_extension(root, "badnet", "badnet-app", Vec::new(), None, false).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(!root.join("@web-services/badnet-app").exists());

    // Missing extension.
    let err = apply_extension(root, "nope", "nope-app", Vec::new(), None, false).unwrap_err();
    assert_eq!(err.exit_code(), 1);
}
