//! JSON API handlers (SPEC-08 Section 4).

use axum::extract::{FromRequest, Multipart, Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::core::errors::HostctlError;
use crate::core::lock::{acquire_lock, LockType};
use crate::deploy::{validate_image_tag, ServiceDeployer};
use crate::runtime::{
    ContainerRuntimeCli, RealContainerRuntimeCli, RealSystemdUserCli, SystemdUserCli,
};
use crate::security::session::{extract_session_cookie, verify_session, Session};
use crate::security::tokens::verify_token;
use crate::security::validate_csrf;
use crate::web::assets::asset_urls;
use crate::web::handlers::{audit_actor, audit_ui, error_status, html_escape, try_lock};
use crate::web::metrics::collect_metrics;
use crate::web::state::AppState;
use crate::web::sync::sync_root;
use crate::web::upload::{deploy_static_upload, receive_multipart};

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())?
        .trim();
    let (scheme, value) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = value.trim();
        if token.is_empty() {
            None
        } else {
            Some(token.to_string())
        }
    } else {
        None
    }
}

fn session_from_headers(state: &AppState, headers: &HeaderMap) -> Option<Session> {
    extract_session_cookie(headers)
        .as_deref()
        .and_then(|token| verify_session(&state.inner.session_key, token))
}

/// `GET /api/v1/health` — public liveness probe.
pub async fn health() -> Response {
    Json(json!({ "status": "ok" })).into_response()
}

/// `GET /api/v1/status` — session or wildcard admin token.
pub async fn status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let mut session_actor: Option<String> = None;
    let mut token_actor: Option<String> = None;

    if let Some(session) = session_from_headers(&state, &headers) {
        session_actor = Some(format!("ui:{}", session.username));
    } else if let Some(raw) = bearer_token(&headers) {
        match verify_token(state.root(), &raw) {
            Ok(Some(record)) => {
                if !record.is_admin() {
                    return json_error(StatusCode::FORBIDDEN, "admin token required");
                }
                token_actor = Some(format!("token:{}", record.label));
            }
            Ok(None) => return json_error(StatusCode::UNAUTHORIZED, "unauthorized"),
            Err(err) => return json_error(error_status(&err), &err.to_string()),
        }
    } else {
        return json_error(StatusCode::UNAUTHORIZED, "unauthorized");
    }

    let root = state.root().to_path_buf();
    let host = state.load_config().unwrap_or_default();
    let payload = tokio::task::spawn_blocking(move || {
        let runtime = host.runtime.resolve();
        let metrics = collect_metrics(&runtime);
        let cards = crate::web::metrics::collect_health_cards(&root, &host);
        let mail_cards = crate::web::metrics::collect_mail_cards(&root);
        let discovered = crate::discovery::DiscoveryManager::scan(&root).ok();
        let networks: Vec<String> = discovered
            .as_ref()
            .map(|d| d.networks.iter().map(|n| n.name.clone()).collect())
            .unwrap_or_default();
        let extensions: Vec<serde_json::Value> = discovered
            .as_ref()
            .map(|d| {
                d.extensions
                    .iter()
                    .map(|ext| {
                        json!({
                            "name": ext.name,
                            "version": ext.version,
                            "kind": ext.kind.as_str(),
                            "enabled": ext.enabled,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let databases: Vec<serde_json::Value> = crate::database::provision::list_inventory(&root)
            .map(|inv| {
                inv.databases
                    .into_iter()
                    .map(|db| {
                        json!({
                            "app": db.app,
                            "engine": db.engine.as_str(),
                            "dbName": db.db_name,
                            "username": db.username,
                            "createdAt": db.created_at,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let engines: Vec<serde_json::Value> = crate::database::provision::list_inventory(&root)
            .map(|inv| {
                inv.engines
                    .into_iter()
                    .map(|e| {
                        json!({
                            "engine": e.engine.as_str(),
                            "version": e.version,
                            "enabled": e.enabled,
                            "network": e.network,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let to_cards = |list: Vec<crate::web::metrics::HealthCard>| -> Vec<serde_json::Value> {
            list.into_iter()
                .map(|c| json!({ "name": c.name, "status": c.status, "detail": c.detail }))
                .collect()
        };
        let service_cards = to_cards(cards.0.clone());
        json!({
            "metrics": metrics,
            "services": service_cards,
            "databases": to_cards(cards.1),
            "mailServers": to_cards(mail_cards),
            "extensions": extensions,
            "caddy": json!({
                "name": cards.2.name,
                "status": cards.2.status,
                "detail": cards.2.detail,
            }),
            "containers": to_cards(cards.0),
            "networks": networks,
            "databasesInventory": databases,
            "engines": engines,
        })
    })
    .await
    .unwrap_or_else(|_| json!({ "error": "status collection failed" }));

    let _ = (&session_actor, &token_actor);
    Json(payload).into_response()
}

/// `POST /api/v1/sync` — session-authenticated full reconciliation.
pub async fn sync(State(state): State<AppState>, axum::Extension(session): axum::Extension<Session>) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "sync host") {
        Ok(lock) => lock,
        Err(err) => {
            audit_ui(state.root(), &session, "api.sync", "host", "failure");
            return json_error(error_status(&err), &err.to_string());
        }
    };
    let root = state.root().to_path_buf();
    let result = sync_root(&root, true).await;
    drop(lock);
    match result {
        Ok(summary) => {
            audit_ui(state.root(), &session, "api.sync", "host", "ok");
            Json(summary).into_response()
        }
        Err(err) => {
            audit_ui(state.root(), &session, "api.sync", "host", "failure");
            json_error(error_status(&err), &err.to_string())
        }
    }
}

enum DeployAuth {
    Token { label: String },
    Session(Session),
}

fn authenticate_deploy(state: &AppState, headers: &HeaderMap, app: &str) -> Result<DeployAuth, Response> {
    if let Some(raw) = bearer_token(headers) {
        match verify_token(state.root(), &raw) {
            Ok(Some(record)) => {
                if !record.allows_deploy(app) {
                    let _ = crate::security::audit::audit(
                        state.root(),
                        &format!("token:{}", record.label),
                        "deploy",
                        app,
                        "forbidden",
                    );
                    return Err(json_error(
                        StatusCode::FORBIDDEN,
                        "token scope does not permit deploying this app",
                    ));
                }
                return Ok(DeployAuth::Token {
                    label: record.label,
                });
            }
            Ok(None) => return Err(json_error(StatusCode::UNAUTHORIZED, "invalid token")),
            Err(err) => return Err(json_error(error_status(&err), &err.to_string())),
        }
    }
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(json_error(StatusCode::UNAUTHORIZED, "invalid authorization header"));
    }
    match session_from_headers(state, headers) {
        Some(session) => Ok(DeployAuth::Session(session)),
        None => Err(json_error(StatusCode::UNAUTHORIZED, "unauthorized")),
    }
}

/// `POST /api/v1/deploy/:name` — bearer deploy token or session.
pub async fn deploy(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    request: axum::extract::Request,
) -> Response {
    let headers = request.headers().clone();
    let auth = match authenticate_deploy(&state, &headers, &name) {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let (actor, session) = match auth {
        DeployAuth::Token { label } => (format!("token:{}", label), None),
        DeployAuth::Session(session) => (format!("ui:{}", session.username), Some(session)),
    };

    if let Err(err) = crate::manifest::validate_name(&name) {
        return json_error(error_status(&err), &err.to_string());
    }
    let root = state.root();
    let static_path = root.join("@statics").join(&name).join("app.json");
    let service_path = root.join("@web-services").join(&name).join("app.json");
    if !static_path.is_file() && !service_path.is_file() {
        return json_error(
            StatusCode::NOT_FOUND,
            &format!("App '{}' not found", name),
        );
    }
    if service_path.is_file() && !static_path.is_file() {
        return deploy_service_json(state, actor, session, name, headers, request).await;
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.starts_with("multipart/form-data") {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Static deploy requires multipart/form-data with a .tar.gz, .tgz, .tar, or .zip archive",
        );
    }

    let max_mb = match state.load_config() {
        Ok(cfg) => cfg.max_upload_mb,
        Err(err) => return json_error(error_status(&err), &err.to_string()),
    };
    let multipart = match <Multipart as FromRequest<AppState>>::from_request(request, &state).await {
        Ok(m) => m,
        Err(_) => return json_error(StatusCode::BAD_REQUEST, "invalid multipart upload"),
    };
    let upload = match receive_multipart(multipart, max_mb).await {
        Ok(u) => u,
        Err(err) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            return json_error(error_status(&err), &err.to_string());
        }
    };

    if let Some(session) = session.as_ref() {
        let header_token = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
        let valid = header_token
            .map(|t| validate_csrf(&session.csrf, Some(t)))
            .unwrap_or(false)
            || validate_csrf(&session.csrf, upload.csrf.as_deref());
        if !valid {
            audit_actor(state.root(), &actor, "deploy", &name, "csrf_rejected");
            return json_error(StatusCode::FORBIDDEN, "csrf validation failed");
        }
    }

    let Some(path) = upload.path.as_deref() else {
        return json_error(StatusCode::BAD_REQUEST, "no archive file was uploaded");
    };
    match deploy_static_upload(&state, &name, path, upload.tag.as_deref()).await {
        Ok(result) => {
            audit_actor(state.root(), &actor, "deploy", &name, "ok");
            Json(result).into_response()
        }
        Err(err) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            let status = error_status(&err);
            let detail = html_escape(&err.to_string());
            (
                status,
                Json(json!({
                    "error": err.to_string(),
                    "detail": detail,
                })),
            )
                .into_response()
        }
    }
}

/// `POST /api/v1/deploy/:service` JSON body `{"tag": "<sha>"}` (SPEC-10).
async fn deploy_service_json(
    state: AppState,
    actor: String,
    session: Option<Session>,
    name: String,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.starts_with("application/json") {
        audit_actor(state.root(), &actor, "deploy", &name, "failure");
        return json_error(
            StatusCode::BAD_REQUEST,
            "Service deploy requires Content-Type: application/json with {\"tag\": \"<sha>\"}",
        );
    }

    if let Some(session) = session.as_ref() {
        let header_token = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
        let valid = header_token
            .map(|t| validate_csrf(&session.csrf, Some(t)))
            .unwrap_or(false);
        if !valid {
            audit_actor(state.root(), &actor, "deploy", &name, "csrf_rejected");
            return json_error(StatusCode::FORBIDDEN, "csrf validation failed");
        }
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ServiceDeployBody {
        tag: String,
    }

    let body = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            return json_error(StatusCode::BAD_REQUEST, "invalid or oversized JSON body");
        }
    };
    let parsed: ServiceDeployBody = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            return json_error(
                StatusCode::BAD_REQUEST,
                "Service deploy body must be JSON {\"tag\": \"<sha>\"}",
            );
        }
    };
    if let Err(err) = validate_image_tag(&parsed.tag) {
        audit_actor(state.root(), &actor, "deploy", &name, "failure");
        return json_error(error_status(&err), &err.to_string());
    }

    let _activity = state.begin_mutation();
    let lock = match acquire_lock(state.root(), LockType::Exclusive, 0) {
        Ok(lock) => lock,
        Err(err) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            let detail = html_escape(&err.to_string());
            return (
                error_status(&err),
                Json(json!({ "error": err.to_string(), "detail": detail })),
            )
                .into_response();
        }
    };
    let config = match state.load_config() {
        Ok(config) => config,
        Err(err) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            let status = error_status(&err);
            let detail = html_escape(&err.to_string());
            return (
                status,
                Json(json!({ "error": err.to_string(), "detail": detail })),
            )
                .into_response();
        }
    };
    let root = state.root().to_path_buf();
    let systemd_user_dir = state
        .inner
        .systemd_user_dir_override
        .clone()
        .unwrap_or_else(crate::database::timer::systemd_user_dir);

    let runtime_desc = config.runtime.resolve();
    let real_runtime;
    let runtime: &dyn ContainerRuntimeCli = match state.inner.service_runtime_override.as_deref() {
        Some(runtime) => runtime,
        None => {
            real_runtime = RealContainerRuntimeCli::new(&runtime_desc);
            &real_runtime
        }
    };
    let real_systemd;
    let systemd: &dyn SystemdUserCli = match state.inner.service_systemd_override.as_deref() {
        Some(systemd) => systemd,
        None => {
            real_systemd = RealSystemdUserCli::new();
            &real_systemd
        }
    };

    let result = ServiceDeployer::deploy(
        &root,
        &name,
        Some(&parsed.tag),
        &config,
        runtime,
        systemd,
        &systemd_user_dir,
        false,
    )
    .await;
    drop(lock);

    match result {
        Ok(summary) => {
            audit_actor(state.root(), &actor, "deploy", &name, "ok");
            if let Err(err) = sync_root(state.root(), false).await {
                tracing::warn!("post-deploy sync failed: {}", err);
            }
            Json(summary).into_response()
        }
        Err(err) => {
            audit_actor(state.root(), &actor, "deploy", &name, "failure");
            let status = error_status(&err);
            let detail = html_escape(&err.to_string());
            (
                status,
                Json(json!({
                    "error": err.to_string(),
                    "detail": detail,
                })),
            )
                .into_response()
        }
    }
}

/// Keep the crate-level error type referenced for documentation/tests.
#[allow(dead_code)]
fn _unused_error(err: HostctlError) -> String {
    let _ = asset_urls();
    err.to_string()
}
