//! MariaDB 11.4 engine template, defaults and SQL helpers (SPEC-06.R1/R5).

use std::path::Path;

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    AppConfig, AppType, BackupConfig, DatabaseEngine, DatabaseEngineManifest, DatabaseSettings,
    ResourceLimits, StorageConfig, StorageDriver, MANIFEST_SCHEMA_VERSION,
};

use crate::runtime::Runtime;

use super::units::render_engine_service_unit;

pub const ENGINE_NAME: &str = "mariadb";
pub const DEFAULT_VERSION: &str = "11.4";
pub const DEFAULT_IMAGE: &str = "docker.io/library/mariadb:11.4";
pub const DEFAULT_PORT: u16 = 3306;
pub const DEFAULT_NETWORK: &str = "database";
pub const DEFAULT_HOST_PATH: &str = "@data/mariadb";
pub const DEFAULT_MOUNT: &str = "/var/lib/mysql";

/// Conservative 1 GB RAM MariaDB tuning defaults.
pub fn default_settings() -> DatabaseSettings {
    DatabaseSettings {
        shared_buffers: Some("96MB".to_string()),
        max_connections: Some(20),
        work_mem: Some("2MB".to_string()),
        maintenance_work_mem: Some("32MB".to_string()),
    }
}

/// Default MariaDB engine manifest.
pub fn default_manifest() -> DatabaseEngineManifest {
    DatabaseEngineManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: ENGINE_NAME.to_string(),
            app_type: AppType::Database,
            enabled: true,
        },
        engine: DatabaseEngine::MariaDB,
        version: DEFAULT_VERSION.to_string(),
        image: DEFAULT_IMAGE.to_string(),
        port: DEFAULT_PORT,
        network: DEFAULT_NETWORK.to_string(),
        storage: StorageConfig {
            driver: StorageDriver::Bind,
            host_path: DEFAULT_HOST_PATH.to_string(),
            mount: DEFAULT_MOUNT.to_string(),
        },
        resources: Some(ResourceLimits {
            memory: "256m".to_string(),
            cpus: 0.4,
        }),
        settings: default_settings(),
        backup: BackupConfig::default(),
    }
}

/// Render the MariaDB root environment file (mode 0600).
pub fn render_env_file(root_password: &str) -> String {
    format!("MARIADB_ROOT_PASSWORD={}\n", root_password)
}

/// Extract the root password from a MariaDB deployment.env file.
pub fn password_from_env(content: &str) -> Option<String> {
    super::credentials::parse_env_value(content, "MARIADB_ROOT_PASSWORD")
}

fn innodb_size(shared_buffers: &str) -> String {
    if let Some(mb) = shared_buffers.strip_suffix("MB") {
        format!("{}M", mb)
    } else if let Some(gb) = shared_buffers.strip_suffix("GB") {
        format!("{}G", gb)
    } else {
        shared_buffers.to_string()
    }
}

/// Render the MariaDB native systemd `.service` unit using the configured
/// OCI runtime backend.
pub fn render_service_unit(
    manifest: &DatabaseEngineManifest,
    root: &Path,
    runtime: &Runtime,
) -> Result<String> {
    if manifest.engine != DatabaseEngine::MariaDB {
        return Err(HostctlError::validation(
            "mariadb::render_service_unit requires a mariadb manifest".to_string(),
        ));
    }
    let shared_buffers = manifest
        .settings
        .shared_buffers
        .as_deref()
        .unwrap_or("96MB");
    let max_connections = manifest.settings.max_connections.unwrap_or(20);
    let buffer_pool = innodb_size(shared_buffers);

    let exec = format!(
        "mariadbd --innodb-buffer-pool-size={buffer_pool} --max-connections={max_connections} --table-open-cache=64 --performance-schema=OFF --character-set-server=utf8mb4 --collation-server=utf8mb4_unicode_ci"
    );
    render_engine_service_unit(manifest, root, &exec, runtime)
}

/// Backwards-compatible Podman-rendered alias.
pub fn render_quadlet(manifest: &DatabaseEngineManifest, root: &Path) -> Result<String> {
    render_service_unit(manifest, root, &Runtime::podman())
}

/// SQL to create/update an app-scoped MariaDB user (privileges only on `<db>.*`).
pub fn role_sql(role: &str, password: &str) -> String {
    format!(
        "CREATE USER IF NOT EXISTS '{role}'@'%' IDENTIFIED BY '{password}';\nALTER USER '{role}'@'%' IDENTIFIED BY '{password}';",
        role = role,
        password = password
    )
}

/// SQL to create the isolated application database.
pub fn create_database_sql(db_name: &str) -> String {
    format!(
        "CREATE DATABASE IF NOT EXISTS `{db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;",
        db = db_name
    )
}

/// SQL granting the app role privileges only on its own database.
pub fn isolate_database_sql(db_name: &str, role: &str) -> String {
    format!(
        "GRANT SELECT, INSERT, UPDATE, DELETE, CREATE, DROP, INDEX, ALTER, REFERENCES, CREATE VIEW, SHOW VIEW, TRIGGER, CREATE ROUTINE, ALTER ROUTINE, EXECUTE, EVENT ON `{db}`.* TO '{role}'@'%';\nFLUSH PRIVILEGES;",
        db = db_name,
        role = role
    )
}

/// SQL to drop an app database and its role.
pub fn drop_sql(db_name: &str, role: &str) -> String {
    format!(
        "DROP DATABASE IF EXISTS `{db}`;\nDROP USER IF EXISTS '{role}'@'%';\nFLUSH PRIVILEGES;",
        db = db_name,
        role = role
    )
}

/// Strip credentials from typical MariaDB dump options for display.
pub fn dump_args(root_password: &str) -> Vec<String> {
    vec![
        "mariadb-dump".to_string(),
        "--protocol=socket".to_string(),
        "-uroot".to_string(),
        format!("--password={}", root_password),
        "--all-databases".to_string(),
        "--single-transaction".to_string(),
        "--quick".to_string(),
        "--routines".to_string(),
        "--triggers".to_string(),
        "--events".to_string(),
        "--add-drop-database".to_string(),
    ]
}

/// Command arguments to restore a MariaDB dump from stdin.
pub fn restore_args(root_password: &str) -> Vec<String> {
    vec![
        "mariadb".to_string(),
        "--protocol=socket".to_string(),
        "-uroot".to_string(),
        format!("--password={}", root_password),
    ]
}

/// Command arguments to execute a SQL statement with the MariaDB client.
pub fn client_args(root_password: &str, sql: &str) -> Vec<String> {
    vec![
        "mariadb".to_string(),
        "--protocol=socket".to_string(),
        "-uroot".to_string(),
        format!("--password={}", root_password),
        "-e".to_string(),
        sql.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_manifest_validates() {
        let manifest = default_manifest();
        manifest.validate_syntax().unwrap();
        assert_eq!(manifest.image, DEFAULT_IMAGE);
        assert_eq!(manifest.port, 3306);
        assert_eq!(manifest.network, "database");
        assert_eq!(manifest.storage.host_path, "@data/mariadb");
        assert_eq!(manifest.storage.mount, "/var/lib/mysql");
    }

    #[test]
    fn render_service_unit_has_no_host_port_and_includes_tuning() {
        let manifest = default_manifest();
        let root = Path::new("/opt/host");
        let unit = render_service_unit(&manifest, root, &Runtime::podman()).unwrap();
        assert!(unit.contains("ExecStart=podman run --name hostctl-db-mariadb"));
        assert!(unit.contains("--network hostctl-net-database"));
        assert!(unit.contains("docker.io/library/mariadb:11.4"));
        assert!(unit.contains("-v /opt/host/@data/mariadb:/var/lib/mysql:Z"));
        assert!(unit.contains("--innodb-buffer-pool-size=96M"));
        assert!(unit.contains("--max-connections=20"));
        assert!(unit.contains("--memory 256m"));
        assert!(!unit.contains("PublishPort"));
        assert!(!unit.contains("-p 3306"));
    }

    #[test]
    fn render_service_unit_docker_has_no_podman_references() {
        let manifest = default_manifest();
        let unit = render_service_unit(&manifest, Path::new("/opt/host"), &Runtime::docker()).unwrap();
        assert!(unit.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
        assert!(unit.contains("ExecStart=docker run --name hostctl-db-mariadb"));
        assert!(!unit.contains("podman"));
    }

    #[test]
    fn env_file_contains_root_password() {
        let env = render_env_file("rootpw");
        assert_eq!(password_from_env(&env).as_deref(), Some("rootpw"));
    }
}
