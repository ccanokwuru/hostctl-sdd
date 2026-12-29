//! PostgreSQL 17 engine template, defaults and SQL helpers (SPEC-06.R1/R4/R5).

use std::path::Path;

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    AppConfig, AppType, BackupConfig, DatabaseEngine, DatabaseEngineManifest, DatabaseSettings,
    ResourceLimits, StorageConfig, StorageDriver, MANIFEST_SCHEMA_VERSION,
};

use crate::runtime::Runtime;

use super::units::render_engine_service_unit;

pub const ENGINE_NAME: &str = "postgres";
pub const DEFAULT_VERSION: &str = "17";
pub const DEFAULT_IMAGE: &str = "docker.io/library/postgres:17-alpine";
pub const DEFAULT_PORT: u16 = 5432;
pub const DEFAULT_NETWORK: &str = "database";
pub const DEFAULT_HOST_PATH: &str = "@data/postgres";
pub const DEFAULT_MOUNT: &str = "/var/lib/postgresql/data";

/// Conservative 1 GB RAM Postgres tuning defaults (SPEC-06.R4).
pub fn default_settings() -> DatabaseSettings {
    DatabaseSettings {
        shared_buffers: Some("96MB".to_string()),
        max_connections: Some(20),
        work_mem: Some("2MB".to_string()),
        maintenance_work_mem: Some("32MB".to_string()),
    }
}

/// Default Postgres engine manifest.
pub fn default_manifest() -> DatabaseEngineManifest {
    DatabaseEngineManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: ENGINE_NAME.to_string(),
            app_type: AppType::Database,
            enabled: true,
        },
        engine: DatabaseEngine::Postgres,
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

/// Render the Postgres superuser environment file (mode 0600).
pub fn render_env_file(superuser_password: &str) -> String {
    format!(
        "POSTGRES_USER=postgres\nPOSTGRES_PASSWORD={}\nPOSTGRES_DB=postgres\n",
        superuser_password
    )
}

/// Extract the superuser password from a Postgres deployment.env file.
pub fn password_from_env(content: &str) -> Option<String> {
    super::credentials::parse_env_value(content, "POSTGRES_PASSWORD")
}

/// Render the Postgres native systemd `.service` unit using the configured
/// OCI runtime backend.
pub fn render_service_unit(
    manifest: &DatabaseEngineManifest,
    root: &Path,
    runtime: &Runtime,
) -> Result<String> {
    if manifest.engine != DatabaseEngine::Postgres {
        return Err(HostctlError::validation(
            "postgres::render_service_unit requires a postgres manifest".to_string(),
        ));
    }
    let shared_buffers = manifest
        .settings
        .shared_buffers
        .as_deref()
        .unwrap_or("96MB");
    let max_connections = manifest.settings.max_connections.unwrap_or(20);
    let work_mem = manifest.settings.work_mem.as_deref().unwrap_or("2MB");
    let maintenance_work_mem = manifest
        .settings
        .maintenance_work_mem
        .as_deref()
        .unwrap_or("32MB");

    let exec = format!(
        "postgres -c shared_buffers={shared_buffers} -c max_connections={max_connections} -c work_mem={work_mem} -c maintenance_work_mem={maintenance_work_mem} -c effective_cache_size=256MB -c max_wal_size=512MB"
    );
    render_engine_service_unit(manifest, root, &exec, runtime)
}

/// Backwards-compatible Podman-rendered alias.
pub fn render_quadlet(manifest: &DatabaseEngineManifest, root: &Path) -> Result<String> {
    render_service_unit(manifest, root, &Runtime::podman())
}

/// SQL to create/update a least-privilege login role (never superuser).
pub fn role_sql(role: &str, password: &str) -> String {
    format!(
        "DO $$\nBEGIN\n  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{role}') THEN\n    CREATE ROLE \"{role}\" LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '{password}';\n  ELSE\n    ALTER ROLE \"{role}\" WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '{password}';\n  END IF;\nEND $$;",
        role = role,
        password = password
    )
}

/// SQL to create the isolated database owned by the app role.
pub fn create_database_sql(db_name: &str, role: &str) -> String {
    format!(
        "CREATE DATABASE \"{db}\" OWNER \"{role}\" ENCODING 'UTF8';",
        db = db_name,
        role = role
    )
}

/// SQL to lock down database privileges to the owning role exclusively.
pub fn isolate_database_sql(db_name: &str, role: &str) -> String {
    format!(
        "REVOKE ALL ON DATABASE \"{db}\" FROM PUBLIC;\nGRANT CONNECT, TEMPORARY ON DATABASE \"{db}\" TO \"{role}\";",
        db = db_name,
        role = role
    )
}

/// SQL to drop an app database and its role.
pub fn drop_sql(db_name: &str, role: &str) -> String {
    format!(
        "DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE);\nDROP ROLE IF EXISTS \"{role}\";",
        db = db_name,
        role = role
    )
}

/// SQL fragment used to check whether a database exists (returns `1` or empty).
pub fn database_exists_sql(db_name: &str) -> String {
    format!(
        "SELECT 1 FROM pg_database WHERE datname = '{}';",
        db_name
    )
}

/// Command arguments (inside the Postgres container) to run a psql statement.
pub fn psql_args(sql: &str) -> Vec<String> {
    vec![
        "psql".to_string(),
        "-U".to_string(),
        "postgres".to_string(),
        "-d".to_string(),
        "postgres".to_string(),
        "-v".to_string(),
        "ON_ERROR_STOP=1".to_string(),
        "-c".to_string(),
        sql.to_string(),
    ]
}

/// Command arguments (inside container) for a full logical backup.
pub fn dump_args() -> Vec<String> {
    vec![
        "pg_dumpall".to_string(),
        "-U".to_string(),
        "postgres".to_string(),
        "--clean".to_string(),
        "--if-exists".to_string(),
        "--exclude-database=postgres".to_string(),
    ]
}

/// Command arguments (inside container) to restore a `pg_dumpall --clean
/// --if-exists` dump from stdin.
///
/// `ON_ERROR_STOP` is intentionally NOT set: pg_dumpall recreates every role
/// including the bootstrap `postgres` role and the currently connected role,
/// producing harmless "already exists"/"cannot be dropped" errors that must not
/// abort the restore (PostgreSQL documentation for `pg_dumpall`).
pub fn restore_args() -> Vec<String> {
    vec![
        "psql".to_string(),
        "-U".to_string(),
        "postgres".to_string(),
        "-d".to_string(),
        "postgres".to_string(),
    ]
}

/// Command arguments to check whether an application database exists.
pub fn database_exists_args(db_name: &str) -> Vec<String> {
    vec![
        "psql".to_string(),
        "-U".to_string(),
        "postgres".to_string(),
        "-d".to_string(),
        "postgres".to_string(),
        "-t".to_string(),
        "-A".to_string(),
        "-c".to_string(),
        database_exists_sql(db_name),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_manifest_validates_and_uses_tuning() {
        let manifest = default_manifest();
        manifest.validate_syntax().unwrap();
        assert_eq!(manifest.image, DEFAULT_IMAGE);
        assert_eq!(manifest.port, 5432);
        assert_eq!(manifest.network, "database");
        assert_eq!(manifest.storage.host_path, "@data/postgres");
        assert_eq!(manifest.settings.shared_buffers.as_deref(), Some("96MB"));
    }

    #[test]
    fn render_service_unit_has_no_host_port_and_includes_tuning() {
        let manifest = default_manifest();
        let root = Path::new("/opt/host");
        let unit = render_service_unit(&manifest, root, &Runtime::podman()).unwrap();
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("# hostctl-sha256:"));
        assert!(unit.contains("ExecStartPre=podman pull docker.io/library/postgres:17-alpine"));
        assert!(unit.contains("ExecStart=podman run --name hostctl-db-postgres"));
        assert!(unit.contains("--network hostctl-net-database"));
        assert!(unit.contains("--network-alias postgres"));
        assert!(unit.contains("--env-file /opt/host/@infrastructure/databases/postgres/deployment.env"));
        assert!(unit.contains("-v /opt/host/@data/postgres:/var/lib/postgresql/data:Z"));
        assert!(unit.contains("-c shared_buffers=96MB"));
        assert!(unit.contains("-c max_connections=20"));
        assert!(unit.contains("-c work_mem=2MB"));
        assert!(unit.contains("-c maintenance_work_mem=32MB"));
        assert!(unit.contains("-c effective_cache_size=256MB"));
        assert!(unit.contains("-c max_wal_size=512MB"));
        assert!(unit.contains("--memory 256m"));
        assert!(unit.contains("--cpus 0.4"));
        assert!(unit.contains("Wants=hostctl-net-database.service"));
        assert!(!unit.contains("PublishPort"));
        assert!(!unit.contains("-p 5432"));
        assert!(!unit.contains("PodmanArgs="));
    }

    #[test]
    fn render_service_unit_is_deterministic_and_docker_aware() {
        let manifest = default_manifest();
        let root = Path::new("/opt/host");
        assert_eq!(
            render_service_unit(&manifest, root, &Runtime::podman()).unwrap(),
            render_service_unit(&manifest, root, &Runtime::podman()).unwrap()
        );
        let docker = render_service_unit(&manifest, root, &Runtime::docker()).unwrap();
        assert!(docker.contains("Environment=DOCKER_HOST=unix://%t/docker.sock"));
        assert!(docker.contains("ExecStart=docker run --name hostctl-db-postgres"));
        assert!(!docker.contains("podman"));
    }

    #[test]
    fn env_file_contains_superuser_password() {
        let env = render_env_file("abcd");
        assert!(env.contains("POSTGRES_PASSWORD=abcd"));
        assert_eq!(password_from_env(&env).as_deref(), Some("abcd"));
    }

    #[test]
    fn sql_helpers_are_least_privilege() {
        let sql = role_sql("api_user", "secret");
        assert!(sql.contains("NOSUPERUSER"));
        assert!(sql.contains("NOCREATEDB"));
        assert!(sql.contains("NOCREATEROLE"));
        assert!(create_database_sql("api_db", "api_user").contains("OWNER \"api_user\""));
        assert!(isolate_database_sql("api_db", "api_user").contains("REVOKE ALL"));
        assert!(drop_sql("api_db", "api_user").contains("DROP DATABASE IF EXISTS"));
    }
}
