//! Per-application database provisioning, listing, connection display and
//! destructive drop (SPEC-06.R6–R8, R11; CONST-13).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    validate_database_name, validate_name, DatabaseEngine, DatabaseEngineManifest,
};

use super::credentials::{
    build_connection_info, default_db_names, generate_password_hex, load_credential,
    load_metadata, now_rfc3339, remove_credential, save_credential, save_metadata,
    write_service_database_url, ConnectionInfo, DatabasesMetadata, ProvisionedDatabase,
};
use super::guard::validate_confirmation;
use super::runtime::DatabaseRuntime;
use super::{container_name, engine_config_dir, list_engine_manifests, load_engine_manifest};
use super::{mariadb, postgres};

/// Options controlling `db create`.
#[derive(Debug, Clone, Default)]
pub struct ProvisionOptions {
    /// Optional explicit database name (default `<app>_db`).
    pub db_name: Option<String>,
    /// Write `DATABASE_URL` into `@web-services/<app>/deployment.env` (0600).
    pub write_env: bool,
    /// Plan without executing SQL or writing files.
    pub dry_run: bool,
}

/// Result of provisioning an application database (never contains a plaintext
/// password; `url` is masked).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionResult {
    pub app: String,
    pub engine: DatabaseEngine,
    pub db_name: String,
    pub username: String,
    pub credential_path: String,
    pub metadata_path: String,
    pub env_written: Option<String>,
    pub url: String,
    pub dry_run: bool,
}

/// Load the engine superuser password for SQL execution.
fn engine_password(root: &Path, engine: DatabaseEngine) -> Result<String> {
    super::backup::engine_env_password(root, engine)
}

/// Provision an isolated database and least-privilege role for `app`.
pub fn create_app_database(
    root: &Path,
    app: &str,
    engine: DatabaseEngine,
    runtime: &dyn DatabaseRuntime,
    options: &ProvisionOptions,
) -> Result<ProvisionResult> {
    validate_name(app)?;
    let manifest = load_engine_manifest(root, engine)?;
    if !manifest.base.enabled {
        return Err(HostctlError::validation(format!(
            "Database engine '{}' is disabled",
            engine.as_str()
        )));
    }

    let (default_db, username) = default_db_names(app);
    let db_name = options
        .db_name
        .clone()
        .unwrap_or(default_db);
    validate_database_name(&db_name)?;

    let mut metadata = load_metadata(root)?;
    if metadata.databases.contains_key(app) {
        return Err(HostctlError::already_exists(format!(
            "Database already provisioned for app '{}'",
            app
        )));
    }
    if metadata
        .databases
        .values()
        .any(|entry| entry.engine == engine && entry.db_name == db_name)
    {
        return Err(HostctlError::validation(format!(
            "Database name '{}' is already provisioned on '{}'",
            db_name,
            engine.as_str()
        )));
    }

    let credential_path = super::credentials::credential_path(root, app);
    let metadata_path = super::credentials::metadata_path(root);
    let masked_url = super::credentials::format_connection_url(
        engine,
        &db_name,
        &username,
        "placeholder",
        false,
    );

    if options.dry_run {
        return Ok(ProvisionResult {
            app: app.to_string(),
            engine,
            db_name,
            username,
            credential_path: credential_path.to_string_lossy().into_owned(),
            metadata_path: metadata_path.to_string_lossy().into_owned(),
            env_written: None,
            url: masked_url,
            dry_run: true,
        });
    }

    let password = generate_password_hex()?;
    let container = container_name(engine);
    match engine {
        DatabaseEngine::Postgres => {
            provision_postgres(
                &manifest,
                &container,
                &db_name,
                &username,
                &password,
                runtime,
            )?;
        }
        DatabaseEngine::MariaDB => {
            let root_password = engine_password(root, engine)?;
            provision_mariadb(
                &container,
                &db_name,
                &username,
                &password,
                &root_password,
                runtime,
            )?;
        }
    }

    // Store secret (0600) and non-secret metadata only after SQL succeeded.
    save_credential(root, app, &password)?;
    let created_at = now_rfc3339();
    metadata.databases.insert(
        app.to_string(),
        ProvisionedDatabase {
            engine,
            db_name: db_name.clone(),
            username: username.clone(),
            created_at,
        },
    );
    save_metadata(root, &metadata)?;

    let full_url =
        super::credentials::format_connection_url(engine, &db_name, &username, &password, true);
    let env_written = if options.write_env {
        write_service_database_url(root, app, &full_url)?
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };

    let masked = super::credentials::format_connection_url(
        engine,
        &db_name,
        &username,
        &password,
        false,
    );
    Ok(ProvisionResult {
        app: app.to_string(),
        engine,
        db_name,
        username,
        credential_path: credential_path.to_string_lossy().into_owned(),
        metadata_path: metadata_path.to_string_lossy().into_owned(),
        env_written,
        url: masked,
        dry_run: false,
    })
}

fn provision_postgres(
    _manifest: &DatabaseEngineManifest,
    container: &str,
    db_name: &str,
    username: &str,
    password: &str,
    runtime: &dyn DatabaseRuntime,
) -> Result<()> {
    // Fail if an untracked database with the same name already exists.
    let exists = runtime.exec_capture(container, &postgres::database_exists_args(db_name))?;
    exists.require_success("checking postgres database existence")?;
    if exists.stdout.trim() == "1" {
        return Err(HostctlError::already_exists(format!(
            "PostgreSQL database '{}' already exists",
            db_name
        )));
    }

    let role_out = runtime.exec_capture(container, &postgres::psql_args(&postgres::role_sql(username, password)))?;
    role_out.require_success("creating postgres role")?;

    let db_out = runtime.exec_capture(
        container,
        &postgres::psql_args(&postgres::create_database_sql(db_name, username)),
    )?;
    db_out.require_success("creating postgres database")?;

    let iso_out = runtime.exec_capture(
        container,
        &postgres::psql_args(&postgres::isolate_database_sql(db_name, username)),
    )?;
    iso_out.require_success("isolating postgres database privileges")?;
    Ok(())
}

fn provision_mariadb(
    container: &str,
    db_name: &str,
    username: &str,
    password: &str,
    root_password: &str,
    runtime: &dyn DatabaseRuntime,
) -> Result<()> {
    let check = runtime.exec_capture(
        container,
        &mariadb::client_args(
            root_password,
            &format!("SHOW DATABASES LIKE '{}';", db_name),
        ),
    )?;
    check.require_success("checking mariadb database existence")?;
    if check
        .stdout
        .lines()
        .any(|line| line.trim() == db_name)
    {
        return Err(HostctlError::already_exists(format!(
            "MariaDB database '{}' already exists",
            db_name
        )));
    }

    let role_out = runtime.exec_capture(
        container,
        &mariadb::client_args(root_password, &mariadb::role_sql(username, password)),
    )?;
    role_out.require_success("creating mariadb user")?;

    let db_out = runtime.exec_capture(
        container,
        &mariadb::client_args(root_password, &mariadb::create_database_sql(db_name)),
    )?;
    db_out.require_success("creating mariadb database")?;

    let grant_out = runtime.exec_capture(
        container,
        &mariadb::client_args(root_password, &mariadb::isolate_database_sql(db_name, username)),
    )?;
    grant_out.require_success("granting mariadb privileges")?;
    Ok(())
}

/// Inventory entry for an installed engine.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSummary {
    pub engine: DatabaseEngine,
    pub version: String,
    pub image: String,
    pub enabled: bool,
    pub network: String,
    pub manifest_path: String,
}

/// Inventory entry for a provisioned application database.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDatabaseSummary {
    pub app: String,
    pub engine: DatabaseEngine,
    pub db_name: String,
    pub username: String,
    pub created_at: String,
}

/// Combined inventory returned by `db list`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInventory {
    pub engines: Vec<EngineSummary>,
    pub databases: Vec<AppDatabaseSummary>,
}

/// List installed database engines and provisioned app databases.
pub fn list_inventory(root: &Path) -> Result<DatabaseInventory> {
    let mut engines = Vec::new();
    for manifest in list_engine_manifests(root)? {
        let path = super::engine_manifest_path(root, manifest.engine.as_str());
        engines.push(EngineSummary {
            engine: manifest.engine,
            version: manifest.version,
            image: manifest.image,
            enabled: manifest.base.enabled,
            network: manifest.network,
            manifest_path: path.to_string_lossy().into_owned(),
        });
    }

    let metadata = load_metadata(root)?;
    let databases = metadata
        .databases
        .into_iter()
        .map(|(app, entry)| AppDatabaseSummary {
            app,
            engine: entry.engine,
            db_name: entry.db_name,
            username: entry.username,
            created_at: entry.created_at,
        })
        .collect();

    Ok(DatabaseInventory {
        engines,
        databases,
    })
}

/// Show connection info for a provisioned application database. Secrets are
/// masked unless `show_secret` is true (SPEC-06.R8).
pub fn connection_info(root: &Path, app: &str, show_secret: bool) -> Result<ConnectionInfo> {
    let metadata = load_metadata(root)?;
    let entry = metadata.databases.get(app).ok_or_else(|| {
        HostctlError::not_found(format!(
            "No database provisioned for app '{}' (run 'hostctl db create {} --engine <engine>')",
            app, app
        ))
    })?;
    let password = load_credential(root, app)?;
    Ok(build_connection_info(app, entry, &password, show_secret))
}

/// Result of dropping an app database.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropResult {
    pub app: String,
    pub engine: DatabaseEngine,
    pub db_name: String,
    pub username: String,
    pub dry_run: bool,
}

/// Drop an application database and role after enforcing the mandatory
/// `--yes --confirm <app>` gate (CONST-13, exit code 8).
pub fn drop_app_database(
    root: &Path,
    app: &str,
    engine: DatabaseEngine,
    yes: bool,
    confirm: Option<&str>,
    runtime: &dyn DatabaseRuntime,
    dry_run: bool,
) -> Result<DropResult> {
    validate_confirmation(yes, confirm, app, &format!("db drop {}", app))?;
    let manifest = load_engine_manifest(root, engine)?;
    let mut metadata = load_metadata(root)?;
    let entry = metadata.databases.get(app).cloned().ok_or_else(|| {
        HostctlError::not_found(format!(
            "No database provisioned for app '{}'",
            app
        ))
    })?;
    if entry.engine != engine {
        return Err(HostctlError::validation(format!(
            "App '{}' is provisioned on engine '{}', not '{}'",
            app,
            entry.engine.as_str(),
            engine.as_str()
        )));
    }

    if !dry_run {
        let container = container_name(engine);
        match engine {
            DatabaseEngine::Postgres => {
                let out = runtime.exec_capture(
                    &container,
                    &postgres::psql_args(&postgres::drop_sql(&entry.db_name, &entry.username)),
                )?;
                out.require_success("dropping postgres database")?;
            }
            DatabaseEngine::MariaDB => {
                let root_password = engine_password(root, engine)?;
                let out = runtime.exec_capture(
                    &container,
                    &mariadb::client_args(
                        &root_password,
                        &mariadb::drop_sql(&entry.db_name, &entry.username),
                    ),
                )?;
                out.require_success("dropping mariadb database")?;
            }
        }

        metadata.databases.remove(app);
        save_metadata(root, &metadata)?;
        remove_credential(root, app)?;
    }

    // Validate the engine manifest before reporting success so corrupt state
    // fails closed.
    manifest.validate_syntax()?;

    Ok(DropResult {
        app: app.to_string(),
        engine,
        db_name: entry.db_name,
        username: entry.username,
        dry_run,
    })
}

/// Remove all provisioned metadata/credentials (used by tests cleanup only).
pub fn reset_provisioned_metadata(root: &Path) -> Result<()> {
    let path = super::credentials::metadata_path(root);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to remove metadata {}: {}",
                path.display(),
                e
            ))
        })?;
    }
    Ok(())
}

/// Convenience helper to validate an engine manifest path directory exists.
pub fn engine_config_dir_exists(root: &Path, engine: DatabaseEngine) -> bool {
    engine_config_dir(root, engine).is_dir()
}

/// Build `DatabasesMetadata` for tests.
pub fn empty_metadata() -> DatabasesMetadata {
    DatabasesMetadata::default()
}

/// Resolve a provisioned app's stored password file path for tests/diagnostics.
pub fn credential_file(root: &Path, app: &str) -> PathBuf {
    super::credentials::credential_path(root, app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::credentials::{load_credential, load_metadata, save_credential, save_metadata, ProvisionedDatabase};
    use crate::database::install::{install_engine_with_dirs, DatabaseDirs, InstallOptions};
    use crate::database::runtime::{ExecOutput, MockDatabaseRuntime};
    use crate::core::config::HostConfig;
    use tempfile::TempDir;

    fn setup_installed_postgres(temp: &TempDir) -> (PathBuf, MockDatabaseRuntime, DatabaseDirs) {
        let root = temp.path().join("root");
        crate::core::config::save_host_config(&root, &HostConfig::default()).unwrap();
        let dirs = DatabaseDirs {
            quadlet_dir: temp.path().join("quadlet"),
            systemd_user_dir: temp.path().join("systemd-user"),
        };
        let runtime = MockDatabaseRuntime::new();
        install_engine_with_dirs(
            &root,
            &HostConfig::default(),
            DatabaseEngine::Postgres,
            &runtime,
            &InstallOptions {
                force: false,
                dry_run: false,
                hostctl_bin: "hostctl".to_string(),
            },
            &dirs,
        )
        .unwrap();
        (root, runtime, dirs)
    }

    #[test]
    fn create_database_executes_least_privilege_sql_and_records_metadata() {
        let temp = TempDir::new().unwrap();
        let (root, runtime, _dirs) = setup_installed_postgres(&temp);
        runtime.push_exec_response(ExecOutput::ok("")); // existence check -> absent
        let service_dir = root.join("@web-services/api");
        fs::create_dir_all(&service_dir).unwrap();

        let result = create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions {
                db_name: None,
                write_env: true,
                dry_run: false,
            },
        )
        .unwrap();

        assert_eq!(result.db_name, "api_db");
        assert_eq!(result.username, "api_user");
        assert!(result.url.contains("********"));
        assert!(!result.url.contains(&load_credential(&root, "api").unwrap()));
        assert!(result.env_written.is_some());

        let calls = runtime.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let all_args: Vec<String> = calls
            .iter()
            .flat_map(|(_, args)| args.iter().cloned())
            .collect();
        let joined = all_args.join(" ");
        assert!(joined.contains("CREATE ROLE"));
        assert!(joined.contains("NOSUPERUSER"));
        assert!(joined.contains("CREATE DATABASE"));
        assert!(joined.contains("REVOKE ALL"));
        assert!(all_args.iter().all(|a| !a.contains("SUPERUSER PASSWORD") || a.contains("NOSUPERUSER")));

        let metadata = load_metadata(&root).unwrap();
        let entry = metadata.databases.get("api").unwrap();
        assert_eq!(entry.db_name, "api_db");
        assert_eq!(entry.username, "api_user");
        let raw = fs::read_to_string(root.join("@runtime/databases.json")).unwrap();
        assert!(!raw.contains(&load_credential(&root, "api").unwrap()));

        let env_path = service_dir.join("deployment.env");
        let env = fs::read_to_string(&env_path).unwrap();
        assert!(env.contains("DATABASE_URL=postgresql://api_user:"));
        assert!(env.contains("@postgres:5432/api_db"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&env_path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(
                fs::metadata(root.join("@runtime/secrets/db-api.env"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn create_database_mariadb_uses_root_password_and_scoped_grant() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        crate::core::config::save_host_config(&root, &HostConfig::default()).unwrap();
        let dirs = DatabaseDirs {
            quadlet_dir: temp.path().join("quadlet"),
            systemd_user_dir: temp.path().join("systemd-user"),
        };
        let runtime = MockDatabaseRuntime::new();
        install_engine_with_dirs(
            &root,
            &HostConfig::default(),
            DatabaseEngine::MariaDB,
            &runtime,
            &InstallOptions {
                force: false,
                dry_run: false,
                hostctl_bin: "hostctl".to_string(),
            },
            &dirs,
        )
        .unwrap();
        runtime.push_exec_response(ExecOutput::ok(""));
        runtime.push_exec_response(ExecOutput::ok(""));
        runtime.push_exec_response(ExecOutput::ok(""));
        runtime.push_exec_response(ExecOutput::ok(""));

        let result = create_app_database(
            &root,
            "web",
            DatabaseEngine::MariaDB,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap();
        assert_eq!(result.db_name, "web_db");
        assert_eq!(result.username, "web_user");
        let calls = runtime.exec_calls.lock().unwrap();
        let last_args = &calls.last().unwrap().1;
        let sql = last_args.last().unwrap();
        assert!(sql.contains("ON `web_db`.* TO 'web_user'@'%'"));
        assert!(!sql.contains("GRANT ALL"));
        let metadata = load_metadata(&root).unwrap();
        assert_eq!(metadata.databases["web"].engine, DatabaseEngine::MariaDB);
    }

    #[test]
    fn duplicate_provisioning_and_existing_untracked_db_are_rejected() {
        let temp = TempDir::new().unwrap();
        let (root, runtime, _dirs) = setup_installed_postgres(&temp);
        runtime.push_exec_response(ExecOutput::ok("")); // absent
        create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap();

        let err = create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 1); // AlreadyExists

        runtime.push_exec_response(ExecOutput::ok("1\n")); // db exists
        let err = create_app_database(
            &root,
            "other",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 1);
    }

    #[test]
    fn connection_info_is_masked_by_default_and_show_secret_opts_in() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let mut meta = DatabasesMetadata::default();
        meta.databases.insert(
            "api".to_string(),
            ProvisionedDatabase {
                engine: DatabaseEngine::Postgres,
                db_name: "api_db".to_string(),
                username: "api_user".to_string(),
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
        );
        save_metadata(root, &meta).unwrap();
        save_credential(root, "api", "secretpassword").unwrap();

        let masked = connection_info(root, "api", false).unwrap();
        assert!(masked.masked);
        assert_eq!(masked.password, "********");
        assert!(!masked.url.contains("secretpassword"));
        let serialized = serde_json::to_string(&masked).unwrap();
        assert!(!serialized.contains("secretpassword"));

        let shown = connection_info(root, "api", true).unwrap();
        assert!(!shown.masked);
        assert!(shown.url.contains("secretpassword"));
    }

    #[test]
    fn list_inventory_includes_engines_and_apps() {
        let temp = TempDir::new().unwrap();
        let (root, runtime, _dirs) = setup_installed_postgres(&temp);
        runtime.push_exec_response(ExecOutput::ok(""));
        create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap();

        let inventory = list_inventory(&root).unwrap();
        assert_eq!(inventory.engines.len(), 1);
        assert_eq!(inventory.engines[0].engine, DatabaseEngine::Postgres);
        assert_eq!(inventory.databases.len(), 1);
        assert_eq!(inventory.databases[0].app, "api");
    }

    #[test]
    fn drop_requires_confirmation_exit_8_and_removes_metadata_when_confirmed() {
        let temp = TempDir::new().unwrap();
        let (root, runtime, _dirs) = setup_installed_postgres(&temp);
        runtime.push_exec_response(ExecOutput::ok(""));
        create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions::default(),
        )
        .unwrap();
        let calls_before = runtime.exec_calls.lock().unwrap().len();

        // Missing --yes, missing --confirm, wrong confirm => exit 8, no SQL.
        for (yes, confirm) in [
            (false, None),
            (false, Some("api")),
            (true, None),
            (true, Some("wrong")),
        ] {
            let err = drop_app_database(
                &root,
                "api",
                DatabaseEngine::Postgres,
                yes,
                confirm,
                &runtime,
                false,
            )
            .unwrap_err();
            assert_eq!(err.exit_code(), 8);
        }
        assert_eq!(runtime.exec_calls.lock().unwrap().len(), calls_before);
        assert!(load_metadata(&root).unwrap().databases.contains_key("api"));

        // Dry-run with valid confirmation performs no SQL and no removal.
        let dry = drop_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            true,
            Some("api"),
            &runtime,
            true,
        )
        .unwrap();
        assert!(dry.dry_run);
        assert_eq!(runtime.exec_calls.lock().unwrap().len(), calls_before);
        assert!(load_metadata(&root).unwrap().databases.contains_key("api"));

        let result = drop_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            true,
            Some("api"),
            &runtime,
            false,
        )
        .unwrap();
        assert_eq!(result.db_name, "api_db");
        assert_eq!(runtime.exec_calls.lock().unwrap().len(), calls_before + 1);
        let last = runtime.last_exec_args().unwrap();
        assert!(last.last().unwrap().contains("DROP DATABASE IF EXISTS"));
        assert!(!load_metadata(&root).unwrap().databases.contains_key("api"));
        assert!(!credential_file(&root, "api").exists());
    }

    #[test]
    fn create_dry_run_does_not_touch_runtime_or_state() {
        let temp = TempDir::new().unwrap();
        let (root, runtime, _dirs) = setup_installed_postgres(&temp);
        let result = create_app_database(
            &root,
            "api",
            DatabaseEngine::Postgres,
            &runtime,
            &ProvisionOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(result.dry_run);
        assert!(runtime.exec_calls.lock().unwrap().is_empty());
        assert!(load_metadata(&root).unwrap().databases.is_empty());
        assert!(!root.join("@runtime/secrets/db-api.env").exists());
    }
}
