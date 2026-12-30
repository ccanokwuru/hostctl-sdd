//! Socket-activated Axum Web UI (Phase 5, SPEC-08, SPEC-09).
//!
//! A single embedded Rust binary serves Askama SSR pages, HTMX partials,
//! JSON APIs and SSE log streams. In production it is launched on demand by
//! `hostctl-ui.socket` (`SD_LISTEN_FDS` FD 3) and exits after an idle timeout
//! so its idle control-plane footprint is zero (CONST-02, SPEC-08.R2).

pub mod assets;
pub mod env;
pub mod handlers;
pub mod metrics;
pub mod middleware;
pub mod sse;
pub mod state;
pub mod sync;
pub mod templates;
pub mod upload;

use std::net::SocketAddr;
use std::time::Duration;

use axum::routing::{delete, get, post};
use axum::Router;
use tokio::net::TcpListener;

use crate::core::errors::{HostctlError, Result};
use crate::security::auth::has_any_user;
use crate::web::handlers::{api, auth, console, databases, extensions, mail, pages, system};
use crate::web::middleware::{
    activity_middleware, auth_middleware, csrf_middleware, security_headers_middleware,
};
use crate::web::state::{now_ms, AppState};

/// Default idle timeout when not configured (SPEC-08.R2).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 600;

/// Idle watchdog poll interval (SPEC-08.R2).
pub const IDLE_POLL_INTERVAL: Duration = Duration::from_secs(15);

/// Placeholder retained for backwards compatibility.
pub fn placeholder() {
    println!("Web module - Phase 5");
}

/// Build the complete Axum application router.
pub fn router(state: AppState) -> Router {
    // Public routes (no session required).
    let public = Router::new()
        .route("/login", get(auth::login_get).post(auth::login_post))
        .route("/setup", get(auth::setup_get).post(auth::setup_post))
        .route("/assets/:hash/:file", get(assets::serve_asset))
        .route("/api/v1/health", get(api::health))
        // These perform their own session-or-token authentication so CI/CD
        // bearer tokens can access them without a browser session.
        .route("/api/v1/status", get(api::status))
        .route("/api/v1/deploy/:name", post(api::deploy));

    // Session-authenticated UI and JSON routes.
    let protected = Router::new()
        .route("/", get(pages::dashboard))
        .route("/partials/metrics", get(pages::metrics_partial))
        .route("/logout", post(auth::logout_post))
        // Apps & statics
        .route("/apps", get(pages::apps_list).post(pages::app_new_post))
        .route("/apps/new", get(pages::app_new_get))
        .route(
            "/apps/:name",
            get(pages::app_detail_get).put(pages::app_update_put),
        )
        .route("/apps/:name/deploy", post(pages::app_deploy_post))
        .route("/apps/:name/rollback", post(pages::app_rollback_post))
        .route("/apps/:name/action", post(pages::app_action_post))
        .route(
            "/apps/:name/env",
            get(pages::app_env_get).put(pages::app_env_put),
        )
        .route("/apps/:name/logs/stream", get(sse::logs_stream))
        // Routes
        .route("/routes", get(console::routes_get))
        .route("/routes/validate", post(console::routes_validate_post))
        .route("/routes/reload", post(console::routes_reload_post))
        // Networks
        .route(
            "/networks",
            get(console::networks_get).post(console::networks_create_post),
        )
        .route("/networks/:name", delete(console::networks_delete))
        // Databases
        .route("/databases", get(databases::databases_get))
        .route(
            "/databases/:engine/install",
            post(databases::engine_install_post),
        )
        .route(
            "/databases/:engine/action",
            post(databases::engine_action_post),
        )
        .route(
            "/databases/:engine/backup",
            post(databases::engine_backup_post),
        )
        .route("/databases/create", post(databases::database_create_post))
        .route("/databases/drop", post(databases::database_drop_post))
        .route(
            "/databases/restore",
            post(databases::database_restore_post),
        )
        .route(
            "/databases/connection/:app",
            get(databases::database_connection_get),
        )
        // System, mail, and extensions
        .route("/system", get(system::system_get))
        .route("/system/sync", post(system::system_sync_post))
        .route("/system/init", post(system::system_init_post))
        .route("/mail", get(mail::mail_get))
        .route("/mail/install", post(mail::mail_install_post))
        .route("/extensions", get(extensions::extensions_get))
        .route("/extensions/apply", post(extensions::extensions_apply_post))
        // Settings & tokens
        .route(
            "/settings",
            get(console::settings_get).post(console::settings_update_post),
        )
        .route("/settings/setup", post(console::settings_setup_post))
        .route("/settings/password", post(console::settings_password_post))
        .route("/settings/tokens", post(console::settings_token_create_post))
        .route(
            "/settings/tokens/:id/revoke",
            post(console::settings_token_revoke_post),
        )
        // JSON API (session only)
        .route("/api/v1/sync", post(api::sync))
        // Auth runs first, then CSRF against the inserted Session extension.
        .route_layer(axum::middleware::from_fn(csrf_middleware))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    public
        .merge(protected)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            activity_middleware,
        ))
        .layer(axum::middleware::from_fn(security_headers_middleware))
        .with_state(state)
}

/// Spawn the periodic idle watchdog task. When `idle_timeout_secs` is `0`
/// the watchdog is disabled. Returns a join handle when spawned.
pub fn spawn_idle_watchdog(
    state: AppState,
    idle_timeout_secs: u64,
    poll_interval: Duration,
) -> Option<tokio::task::JoinHandle<()>> {
    if idle_timeout_secs == 0 {
        return None;
    }
    Some(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(poll_interval);
        // First tick completes immediately; consume it so the timeout is
        // measured from server start.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if state.is_idle(now_ms(), idle_timeout_secs) {
                tracing::info!(
                    idle_timeout_secs,
                    "Web UI idle timeout reached; shutting down"
                );
                state.trigger_shutdown();
                break;
            }
        }
    }))
}

/// Serve the Web UI until an idle timeout or Ctrl-C triggers shutdown.
///
/// Binds to the socket passed by `hostctl-ui.socket` (`SD_LISTEN_FDS` FD 3)
/// when present, otherwise binds `listen_addr` (default `127.0.0.1:9090`).
pub async fn serve(
    state: AppState,
    listen_override: Option<String>,
    idle_timeout_secs: u64,
) -> Result<()> {
    serve_with_poll(
        state,
        listen_override,
        idle_timeout_secs,
        IDLE_POLL_INTERVAL,
    )
    .await
}

/// Same as [`serve`] with an explicit idle-watchdog poll interval. Used by
/// integration tests to verify idle-timeout shutdown without waiting 15s.
pub async fn serve_with_poll(
    state: AppState,
    listen_override: Option<String>,
    idle_timeout_secs: u64,
    poll_interval: Duration,
) -> Result<()> {
    let config = state.load_config().unwrap_or_default();
    let listen_addr = listen_override.unwrap_or_else(|| config.ui.listen.clone());
    crate::web::sync::validate_listen_addr(&listen_addr)?;

    match auth::bootstrap_admin_from_env(state.root()) {
        Ok(Some(username)) => {
            tracing::warn!(
                "Bootstrapped initial admin '{}' from environment; remove HOSTCTL_ADMIN_PASSWORD",
                username
            );
        }
        Ok(None) => {
            if !has_any_user(state.root()).unwrap_or(false) {
                let banner = "No admin account configured. Open /setup (or run `hostctl ui password` over SSH) before logging in.";
                tracing::warn!("{}", banner);
                eprintln!("[hostctl] {}", banner);
            }
        }
        Err(err) => {
            eprintln!("[hostctl] failed to bootstrap admin from environment: {}", err);
        }
    }

    let listener = match listenfd::ListenFd::from_env().take_tcp_listener(0) {
        Ok(Some(std_listener)) => {
            std_listener.set_nonblocking(true).map_err(|e| {
                HostctlError::io_error(format!("Failed to configure systemd socket: {}", e))
            })?;
            TcpListener::from_std(std_listener).map_err(|e| {
                HostctlError::io_error(format!("Failed to adopt systemd socket: {}", e))
            })?
        }
        Ok(None) => TcpListener::bind(&listen_addr).await.map_err(|e| {
            HostctlError::io_error(format!("Failed to bind {}: {}", listen_addr, e))
        })?,
        Err(err) => {
            return Err(HostctlError::io_error(format!(
                "Failed to read socket activation environment: {}",
                err
            )));
        }
    };
    let local_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| listen_addr.clone());
    tracing::info!("hostctl Web UI listening on {}", local_addr);

    let app = router(state.clone());
    let _watchdog = spawn_idle_watchdog(state.clone(), idle_timeout_secs, poll_interval);

    let mut shutdown_rx = state.subscribe_shutdown();
    let shutdown = async move {
        tokio::select! {
            _ = async {
                loop {
                    if shutdown_rx.changed().await.is_err() {
                        // Sender dropped: wait forever.
                        std::future::pending::<()>().await;
                    }
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            } => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    };

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|e| HostctlError::io_error(format!("Web UI server error: {}", e)))?;
    Ok(())
}
