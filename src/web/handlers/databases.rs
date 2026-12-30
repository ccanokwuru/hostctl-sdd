//! Database management handlers (SPEC-06, SPEC-08, CONST-13).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use crate::core::errors::{HostctlError, Result};
use crate::database::backup::{backup_engine, restore_engine};
use crate::database::guard::validate_confirmation;
use crate::database::install::{install_engine, InstallOptions};
use crate::database::provision::{
    connection_info, create_app_database, drop_app_database, list_inventory, ProvisionOptions,
};
use crate::database::runtime::RealDatabaseRuntime;
use crate::database::{
    backups_dir, list_engine_manifests, load_engine_manifest, DatabaseEngine,
};
use crate::security::session::Session;
use crate::web::handlers::{
    audit_ui, error_status, form_bool, layout, redirect_flash, render_status, try_lock, FlashQuery,
};
use crate::web::state::AppState;
use crate::web::templates::{BackupRow, DatabasesTemplate, DbRow, EngineRow};

fn parse_engine(raw: &str) -> Result<DatabaseEngine> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Ok(DatabaseEngine::Postgres),
        "mariadb" | "mysql" => Ok(DatabaseEngine::MariaDB),
        other => Err(HostctlError::validation(format!(
            "Unknown database engine '{}'",
            other
        ))),
    }
}

fn backup_rows(root: &Path) -> Vec<BackupRow> {
    let mut rows = Vec::new();
    for engine in [DatabaseEngine::Postgres, DatabaseEngine::MariaDB] {
        let dir = backups_dir(root, engine);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if entry.path().is_file() {
                rows.push(BackupRow {
                    engine: engine.as_str().to_string(),
                    file: name,
                });
            }
        }
    }
    rows.sort_by(|a, b| a.engine.cmp(&b.engine).then(a.file.cmp(&b.file)));
    rows
}

fn collect_databases(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    status: StatusCode,
) -> Response {
    let engines: Vec<EngineRow> = list_engine_manifests(state.root())
        .unwrap_or_default()
        .into_iter()
        .map(|m| EngineRow {
            name: m.engine.as_str().to_string(),
            version: m.version,
            enabled: m.base.enabled,
            image: m.image,
        })
        .collect();
    let databases: Vec<DbRow> = list_inventory(state.root())
        .map(|inv| {
            inv.databases
                .into_iter()
                .map(|db| {
                    let conn = connection_info(state.root(), &db.app, false).ok();
                    DbRow {
                        app: db.app,
                        engine: db.engine.as_str().to_string(),
                        db_name: db.db_name,
                        username: db.username,
                        created_at: db.created_at,
                        host: conn.as_ref().map(|c| c.host.clone()).unwrap_or_default(),
                        port: conn.as_ref().map(|c| c.port).unwrap_or(0),
                        password_masked: conn
                            .as_ref()
                            .map(|c| c.password.clone())
                            .unwrap_or_else(|| "********".to_string()),
                        url_masked: conn.map(|c| c.url).unwrap_or_default(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let backups = backup_rows(state.root());
    let template = DatabasesTemplate {
        layout: layout(session, "databases"),
        error,
        flash,
        engines,
        databases,
        backups,
    };
    render_status(status, &template)
}

pub async fn databases_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    collect_databases(&state, &session, None, query.flash, StatusCode::OK)
}

async fn finish_mutation(
    state: &AppState,
    session: &Session,
    action: &str,
    target: &str,
    result: Result<String>,
) -> Response {
    match result {
        Ok(message) => {
            audit_ui(state.root(), session, action, target, "ok");
            redirect_flash("/databases", &message)
        }
        Err(err) => {
            audit_ui(state.root(), session, action, target, "failure");
            let status = error_status(&err);
            collect_databases(state, session, Some(err.to_string()), None, status)
        }
    }
}

pub async fn engine_install_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(engine_name): AxumPath<String>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "install database engine") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let result: Result<String> = (|| {
        let engine = parse_engine(&engine_name)?;
        let config = state.load_config()?;
        let runtime = RealDatabaseRuntime::new(config.runtime.resolve());
        let options = InstallOptions {
            force: false,
            dry_run: false,
            hostctl_bin: std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "hostctl".to_string()),
        };
        let res = install_engine(state.root(), &config, engine, &runtime, &options)?;
        Ok(format!("Installed database engine '{}'", res.engine.as_str()))
    })();
    drop(lock);
    finish_mutation(&state, &session, "db.install", &engine_name, result).await
}

pub async fn engine_action_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(engine_name): AxumPath<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let action = form.get("action").map(|s| s.trim()).unwrap_or("");
    if !matches!(action, "start" | "stop" | "restart") {
        return collect_databases(
            &state,
            &session,
            Some("Invalid action; expected start, stop, or restart".to_string()),
            None,
            StatusCode::BAD_REQUEST,
        );
    }
    let engine = match parse_engine(&engine_name) {
        Ok(e) => e,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "control database engine") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    // Use an explicit argument array, never shell interpolation (CONST-10).
    let unit = format!("hostctl-db-{}.service", engine.as_str());
    let action_owned = action.to_string();
    let outcome = tokio::task::spawn_blocking(move || {
        crate::runtime::systemctl_user_action(&action_owned, &unit)
    })
    .await;
    drop(lock);
    let result: Result<String> = match outcome {
        Ok(Ok(())) => Ok(format!("Database {} {} requested", engine.as_str(), action)),
        Ok(Err(err)) => Err(err),
        Err(err) => Err(HostctlError::io_error(format!(
            "Task join error: {}",
            err
        ))),
    };
    finish_mutation(
        &state,
        &session,
        &format!("db.{}", action),
        engine.as_str(),
        result,
    )
    .await
}

pub async fn engine_backup_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(engine_name): AxumPath<String>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "back up database engine") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let result: Result<String> = (|| {
        let engine = parse_engine(&engine_name)?;
        let config = state.load_config()?;
        let manifest = load_engine_manifest(state.root(), engine)?;
        let runtime = RealDatabaseRuntime::new(config.runtime.resolve());
        let res = backup_engine(state.root(), &config, &manifest, &runtime, false)?;
        Ok(format!("Backup created: {}", res.file))
    })();
    drop(lock);
    finish_mutation(&state, &session, "db.backup", &engine_name, result).await
}

pub async fn database_create_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "create app database") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let app = form.get("app").map(|s| s.trim().to_string()).unwrap_or_default();
    let result: Result<String> = (|| {
        let engine = parse_engine(form.get("engine").map(|s| s.as_str()).unwrap_or(""))?;
        let config = state.load_config()?;
        let runtime = RealDatabaseRuntime::new(config.runtime.resolve());
        let options = ProvisionOptions {
            db_name: form
                .get("db_name")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            write_env: form_bool(&form, "write_env"),
            dry_run: false,
        };
        let res = create_app_database(state.root(), &app, engine, &runtime, &options)?;
        Ok(format!(
            "Provisioned database '{}' for app '{}'",
            res.db_name, res.app
        ))
    })();
    drop(lock);
    finish_mutation(&state, &session, "db.create", &app, result).await
}

pub async fn database_drop_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let app = form.get("app").map(|s| s.trim().to_string()).unwrap_or_default();
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "drop app database") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let result: Result<String> = (|| {
        let engine = parse_engine(form.get("engine").map(|s| s.as_str()).unwrap_or(""))?;
        let confirm = form.get("confirm").map(|s| s.as_str());
        // CONST-13: destructive confirmation must match the app name.
        validate_confirmation(true, confirm, &app, &format!("db drop {}", app))?;
        let config = state.load_config()?;
        let runtime = RealDatabaseRuntime::new(config.runtime.resolve());
        let res = drop_app_database(state.root(), &app, engine, true, confirm, &runtime, false)?;
        Ok(format!(
            "Dropped database '{}' for app '{}'",
            res.db_name, res.app
        ))
    })();
    drop(lock);
    finish_mutation(&state, &session, "db.drop", &app, result).await
}

#[derive(Debug, Default, Deserialize)]
pub struct ConnectionQuery {
    pub reveal: Option<String>,
}

pub async fn database_connection_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(app): AxumPath<String>,
    Query(query): Query<ConnectionQuery>,
) -> Response {
    let reveal = query
        .reveal
        .as_deref()
        .map(|v| v.trim().to_ascii_lowercase())
        .map(|v| matches!(v.as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let result = connection_info(state.root(), &app, reveal);
    let mut response = match result {
        Ok(info) => {
            if reveal {
                audit_ui(
                    state.root(),
                    &session,
                    "db.connection.reveal",
                    &app,
                    "ok",
                );
            }
            axum::Json(info).into_response()
        }
        Err(err) => {
            if reveal {
                audit_ui(
                    state.root(),
                    &session,
                    "db.connection.reveal",
                    &app,
                    "failure",
                );
            }
            let status = error_status(&err);
            (
                status,
                axum::Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response()
        }
    };
    // Connection details may contain secrets on explicit reveal.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub async fn database_restore_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "restore database engine") {
        Ok(lock) => lock,
        Err(err) => {
            return collect_databases(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
        }
    };
    let engine_label = form
        .get("engine")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let result: Result<String> = (|| {
        let engine = parse_engine(&engine_label)?;
        let confirm = form.get("confirm").map(|s| s.as_str());
        // CONST-13: typed confirmation must equal the engine name.
        validate_confirmation(
            true,
            confirm,
            engine.as_str(),
            &format!("db restore {}", engine.as_str()),
        )?;
        let file_raw = form.get("file").map(|s| s.trim()).unwrap_or("");
        if file_raw.is_empty() {
            return Err(HostctlError::validation("Backup file is required"));
        }
        let base = backups_dir(state.root(), engine);
        let canonical_base = fs::canonicalize(&base).unwrap_or(base.clone());
        let candidate: PathBuf = if Path::new(file_raw).is_absolute() {
            PathBuf::from(file_raw)
        } else {
            base.join(file_raw)
        };
        let canonical = fs::canonicalize(&candidate).map_err(|_| {
            HostctlError::not_found(format!("Backup file not found: {}", candidate.display()))
        })?;
        if !canonical.starts_with(&canonical_base) {
            return Err(HostctlError::path_traversal(
                "Backup file must reside in the engine backup directory",
            ));
        }
        let config = state.load_config()?;
        let manifest = load_engine_manifest(state.root(), engine)?;
        let runtime = RealDatabaseRuntime::new(config.runtime.resolve());
        let res = restore_engine(state.root(), &config, &manifest, &runtime, &canonical, false)?;
        Ok(format!(
            "Restored {} from {}",
            res.engine, res.restored_from
        ))
    })();
    drop(lock);
    finish_mutation(
        &state,
        &session,
        "db.restore",
        &engine_label,
        result,
    )
    .await
}
