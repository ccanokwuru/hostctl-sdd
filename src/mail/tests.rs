//! Mail server manifest, install, and lifecycle tests (SPEC-12).

use std::fs;

use tempfile::TempDir;

use super::*;
use crate::mail::install::install_mail_server_with_dirs;
use crate::core::config::{save_host_config, HostConfig};
use crate::manifest::{
    AppConfig, AppType, MailEngine, MailServerManifest, MailTlsMode, MANIFEST_SCHEMA_VERSION,
};
use crate::units::renderer::render_mail_service_unit;

fn sample_manifest(name: &str) -> MailServerManifest {
    MailServerManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: name.to_string(),
            app_type: AppType::Mail,
            enabled: true,
        },
        engine: MailEngine::UwuMail,
        hostname: "mail.example.com".to_string(),
        domains: vec!["example.com".to_string()],
        image: "ghcr.io/minifyx/uwumail-server:latest".to_string(),
        proxy_port: 8080,
        networks: vec!["public-web".to_string()],
        resources: None,
        managesieve: true,
        tls_mode: MailTlsMode::Acme,
        trusted_proxies: Vec::new(),
        env_file: "deployment.env".to_string(),
    }
}

fn setup_root() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("@config")).unwrap();
    save_host_config(root, &HostConfig::default()).unwrap();
    temp
}

#[test]
fn mail_config_contains_fixed_listeners_and_trusted_proxies() {
    let mut mail = sample_manifest("mail");
    mail.managesieve = false;
    mail.tls_mode = MailTlsMode::SelfSigned;
    mail.trusted_proxies = vec!["127.0.0.1".to_string(), "10.0.0.0/8".to_string()];

    let host = HostConfig::default();
    let config = render_mail_config(&mail, &host);
    assert!(config.contains("hostname = \"mail.example.com\""));
    assert!(config.contains("smtp = \"[::]:25\""));
    assert!(config.contains("submission = \"[::]:587\""));
    assert!(config.contains("submissions = \"[::]:465\""));
    assert!(config.contains("imaps = \"[::]:993\""));
    assert!(config.contains("managesieve = \"\""));
    assert!(config.contains("http = \"\""));
    assert!(config.contains("https = \"\""));
    assert!(config.contains("proxy = \"[::]:8080\""));
    assert!(config.contains("mode = \"self-signed\""));
    assert!(config.contains("trusted_proxies = [\"127.0.0.1\", \"10.0.0.0/8\"]"));

    let mut staging_host = HostConfig::default();
    staging_host.acme_staging = true;
    let staging = render_mail_config(&mail, &staging_host);
    assert!(staging.contains(&format!(
        "acme_directory = \"{}\"",
        crate::mail::config::ACME_STAGING_DIRECTORY
    )));
}

#[test]
fn mail_install_dry_run_writes_nothing_and_runs_no_runtime() {
    let temp = setup_root();
    let root = temp.path();
    let host = HostConfig::default();
    let manifest = sample_manifest("mail");
    let runtime = MockMailRuntime::default();
    let units = TempDir::new().unwrap();
    let dirs = MailDirs {
        systemd_user_dir: units.path().to_path_buf(),
    };

    let result = install_mail_server_with_dirs(
        root,
        &host,
        &manifest,
        &runtime,
        &MailInstallOptions { dry_run: true },
        &dirs,
    )
    .unwrap();
    assert!(result.dry_run);
    assert_eq!(result.unit, "hostctl-mail-mail");
    assert!(!root.join("@infrastructure/mail").exists());
    assert!(!root.join("@data/mail").exists());
    assert!(runtime.pull_calls.lock().unwrap().is_empty());
    assert!(runtime.start_calls.lock().unwrap().is_empty());
    assert_eq!(*runtime.daemon_reload_calls.lock().unwrap(), 0);
    assert!(fs::read_dir(units.path()).unwrap().next().is_none());
}

#[test]
fn mail_install_writes_manifest_config_env_and_units() {
    let temp = setup_root();
    let root = temp.path();
    let host = HostConfig::default();
    let manifest = sample_manifest("mail");
    let runtime = MockMailRuntime::default();
    let units = TempDir::new().unwrap();
    let dirs = MailDirs {
        systemd_user_dir: units.path().to_path_buf(),
    };

    let result = install_mail_server_with_dirs(
        root,
        &host,
        &manifest,
        &runtime,
        &MailInstallOptions { dry_run: false },
        &dirs,
    )
    .unwrap();
    assert!(!result.dry_run);
    assert_eq!(
        runtime.pull_calls.lock().unwrap().as_slice(),
        &["ghcr.io/minifyx/uwumail-server:latest".to_string()]
    );
    assert_eq!(*runtime.daemon_reload_calls.lock().unwrap(), 1);
    assert_eq!(
        runtime.start_calls.lock().unwrap().as_slice(),
        &["hostctl-mail-mail".to_string()]
    );

    // Manifest and rendered config are persisted.
    let loaded = load_mail_manifest(root, "mail").unwrap();
    assert_eq!(loaded.hostname, "mail.example.com");
    assert_eq!(loaded.domains, vec!["example.com"]);
    let config_path = mail_config_path(root, "mail");
    assert!(config_path.is_file());
    assert!(fs::read_to_string(&config_path)
        .unwrap()
        .contains("proxy = \"[::]:8080\""));

    // Env file exists and is empty; data directory exists.
    let env_path = root.join("@infrastructure/mail/mail/deployment.env");
    assert!(env_path.is_file());
    assert_eq!(fs::read(&env_path).unwrap(), b"");
    assert!(mail_data_dir(root, "mail").is_dir());
    assert!(root.join("@networks/public-web.json").is_file());

    // Units staged and installed to the systemd user directory.
    let staged = root.join("@units/mail/hostctl-mail-mail.service");
    let installed = units.path().join("hostctl-mail-mail.service");
    assert!(staged.is_file());
    assert!(installed.is_file());
    let unit = fs::read_to_string(&installed).unwrap();
    assert!(unit.contains("ExecStartPre=podman pull ghcr.io/minifyx/uwumail-server:latest"));
    assert!(unit.contains("--config /config/config.toml serve"));
    assert_eq!(
        unit,
        render_mail_service_unit(&manifest, root, &crate::runtime::Runtime::podman())
    );

    // Second install preserves an existing env file and overwrites config.
    fs::write(&env_path, b"SECRET=keep\n").unwrap();
    install_mail_server_with_dirs(
        root,
        &host,
        &manifest,
        &runtime,
        &MailInstallOptions { dry_run: false },
        &dirs,
    )
    .unwrap();
    assert_eq!(fs::read(&env_path).unwrap(), b"SECRET=keep\n");
}

#[test]
fn mail_install_rejects_disabled_or_missing_network_before_writing() {
    let temp = setup_root();
    let root = temp.path();
    let host = HostConfig::default();
    let runtime = MockMailRuntime::default();
    let units = TempDir::new().unwrap();
    let dirs = MailDirs {
        systemd_user_dir: units.path().to_path_buf(),
    };

    let mut manifest = sample_manifest("mail");
    manifest.networks = vec!["missing-net".to_string()];
    let err = install_mail_server_with_dirs(
        root,
        &host,
        &manifest,
        &runtime,
        &MailInstallOptions { dry_run: false },
        &dirs,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(!root.join("@infrastructure/mail").exists());
    assert!(runtime.pull_calls.lock().unwrap().is_empty());

    // Present but disabled public-web is rejected too.
    fs::create_dir_all(root.join("@networks")).unwrap();
    let network = crate::manifest::NetworkManifest {
        schema_version: 1,
        name: "public-web".to_string(),
        driver: "bridge".to_string(),
        internal: false,
        enabled: false,
    };
    fs::write(
        root.join("@networks/public-web.json"),
        serde_json::to_vec_pretty(&network).unwrap(),
    )
    .unwrap();
    let err = install_mail_server_with_dirs(
        root,
        &host,
        &sample_manifest("mail"),
        &runtime,
        &MailInstallOptions { dry_run: false },
        &dirs,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(!root.join("@infrastructure/mail").exists());
}

#[test]
fn mail_list_lists_only_valid_manifests() {
    let temp = setup_root();
    let root = temp.path();
    let manifest = sample_manifest("mail");
    save_mail_manifest(root, &manifest).unwrap();
    let listed = list_mail_manifests(root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].base.name, "mail");

    // A directory without app.json is ignored.
    fs::create_dir_all(root.join("@infrastructure/mail/empty")).unwrap();
    assert_eq!(list_mail_manifests(root).unwrap().len(), 1);
}
