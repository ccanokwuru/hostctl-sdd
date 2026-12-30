//! Routes, Networks and Settings handlers (SPEC-08 Section 3, SPEC-09).

use std::collections::HashMap;
use std::fs;

use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Extension;

use crate::core::config::{
    load_host_config, save_host_config, NetworkManifest, PublicExposureConfig, MANIFEST_SCHEMA_VERSION,
};
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic};
use crate::discovery::DiscoveryManager;
use crate::manifest::validate_network_name;
use crate::security::auth::{set_password, verify_user};
use crate::security::session::Session;
use crate::security::tokens::{create_token, list_tokens, revoke_token, scopes_for_apps};
use crate::web::handlers::{
    audit_ui, error_page, error_status, form_bool, fragment, layout, redirect_flash, render_status,
    try_lock, FlashQuery,
};
use crate::web::state::AppState;
use crate::web::sync::{reload_routes, sync_root};
use crate::web::templates::{
    NetworksTemplate, NetworkRow, RoutesTemplate, SettingsTemplate, TokenRow,
};
use crate::routing::{active_routes_path, compile_routes_from_root, validate_routes};

async fn render_routes(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    status: StatusCode,
) -> Response {
    let root = state.root();
    let compiled = compile_routes_from_root(root);
    let (compiled_text, compile_error) = match compiled {
        Ok(text) => (text, None),
        Err(err) => (String::new(), Some(err.to_string())),
    };
    let active = fs::read_to_string(active_routes_path(root)).unwrap_or_default();
    let matches_active = !compiled_text.is_empty()
        && !active.is_empty()
        && compiled_text.trim() == active.trim();
    let validation_status = if compile_error.is_some() {
        "compilation failed".to_string()
    } else if matches_active {
        "active routes match compiled".to_string()
    } else {
        "staged routes pending reload".to_string()
    };
    let template = RoutesTemplate {
        layout: layout(session, "routes"),
        error: error.or(compile_error),
        flash,
        matches_active,
        validation_status,
        compiled: compiled_text,
        active,
    };
    render_status(status, &template)
}

pub async fn routes_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_routes(&state, &session, None, query.flash, StatusCode::OK).await
}

pub async fn routes_validate_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "validate routes") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_routes(
                &state,
                &session,
                Some(err.to_string()),
                None,
                status,
            )
            .await;
        }
    };
    let result: Result<()> = async {
        let root = state.root().to_path_buf();
        let compiled = compile_routes_from_root(&root)?;
        let caddy = state.caddy_cli()?;
        validate_routes(&root, &compiled, caddy.as_ref()).await?;
        Ok(())
    }
    .await;
    drop(lock);
    match result {
        Ok(()) => {
            audit_ui(state.root(), &session, "routes.validate", "routes.caddy", "ok");
            render_routes(
                &state,
                &session,
                None,
                Some("Routes validation succeeded (active routes unchanged)".to_string()),
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            audit_ui(
                state.root(),
                &session,
                "routes.validate",
                "routes.caddy",
                "failure",
            );
            let status = error_status(&err);
            render_routes(&state, &session, Some(err.to_string()), None, status).await
        }
    }
}

pub async fn routes_reload_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "reload routes") {
        Ok(lock) => lock,
        Err(err) => {
            return render_routes(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
            .await
        }
    };
    let result = reload_routes(state.root()).await;
    drop(lock);
    match result {
        Ok(()) => {
            audit_ui(state.root(), &session, "routes.reload", "routes.caddy", "ok");
            render_routes(
                &state,
                &session,
                None,
                Some("Routes validated and reloaded".to_string()),
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            audit_ui(state.root(), &session, "routes.reload", "routes.caddy", "failure");
            let status = error_status(&err);
            render_routes(&state, &session, Some(err.to_string()), None, status).await
        }
    }
}

fn collect_network_rows(root: &std::path::Path) -> Result<Vec<NetworkRow>> {
    let discovered = DiscoveryManager::scan(root)?;
    let mut rows = Vec::new();
    for net in &discovered.networks {
        let mut members: Vec<String> = discovered
            .services
            .iter()
            .filter(|svc| svc.networks.iter().any(|n| n.name == net.name))
            .map(|svc| svc.base.name.clone())
            .collect();
        for db in &discovered.databases {
            if db.network == net.name && db.base.enabled {
                members.push(format!("db:{}", db.base.name));
            }
        }
        members.sort();
        rows.push(NetworkRow {
            name: net.name.clone(),
            driver: net.driver.clone(),
            internal: net.internal,
            enabled: net.enabled,
            default: matches!(net.name.as_str(), "public-web" | "database" | "internal"),
            members: members.join(", "),
        });
    }
    Ok(rows)
}

async fn render_networks(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    status: StatusCode,
) -> Response {
    let (rows, scan_error) = match collect_network_rows(state.root()) {
        Ok(rows) => (rows, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let template = NetworksTemplate {
        layout: layout(session, "networks"),
        error: error.or(scan_error),
        flash,
        networks: rows,
    };
    render_status(status, &template)
}

pub async fn networks_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_networks(&state, &session, None, query.flash, StatusCode::OK).await
}

pub async fn networks_create_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "create network") {
        Ok(lock) => lock,
        Err(err) => {
            return render_networks(
                &state,
                &session,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
            .await
        }
    };
    let result: Result<String> = (|| {
        let name = form.get("name").map(|s| s.trim()).unwrap_or("");
        validate_network_name(name)?;
        let driver = form
            .get("driver")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("bridge");
        let manifest = NetworkManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: name.to_string(),
            driver: driver.to_string(),
            internal: form_bool(&form, "internal"),
            enabled: true,
        };
        manifest.validate()?;
        let dir = state.root().join("@networks");
        ensure_dir_default(&dir)?;
        let path = dir.join(format!("{}.json", name));
        if path.exists() {
            return Err(HostctlError::already_exists(format!(
                "Network '{}' already exists",
                name
            )));
        }
        let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
        json.push(b'\n');
        write_atomic(&path, &json)?;
        Ok(name.to_string())
    })();
    match result {
        Ok(name) => {
            let sync_result = sync_root(state.root(), false).await;
            drop(lock);
            if let Err(err) = sync_result {
                audit_ui(state.root(), &session, "network.create", &name, "failure");
                return render_networks(
                    &state,
                    &session,
                    Some(err.to_string()),
                    None,
                    error_status(&err),
                )
                .await;
            }
            audit_ui(state.root(), &session, "network.create", &name, "ok");
            redirect_flash("/networks", "Network created")
        }
        Err(err) => {
            drop(lock);
            audit_ui(
                state.root(),
                &session,
                "network.create",
                form.get("name").map(|s| s.as_str()).unwrap_or(""),
                "failure",
            );
            let status = error_status(&err);
            render_networks(&state, &session, Some(err.to_string()), None, status).await
        }
    }
}

pub async fn networks_delete(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "remove network") {
        Ok(lock) => lock,
        Err(err) => return fragment(error_status(&err), "alert error", &err.to_string()),
    };
    if let Err(err) = validate_network_name(&name) {
        drop(lock);
        return fragment(error_status(&err), "alert error", &err.to_string());
    }
    let rows = match collect_network_rows(state.root()) {
        Ok(rows) => rows,
        Err(err) => {
            drop(lock);
            return fragment(error_status(&err), "alert error", &err.to_string());
        }
    };
    let Some(row) = rows.into_iter().find(|r| r.name == name) else {
        drop(lock);
        return fragment(
            StatusCode::NOT_FOUND,
            "alert error",
            &format!("Network '{}' not found", name),
        );
    };
    if !row.members.is_empty() {
        drop(lock);
        return fragment(
            StatusCode::CONFLICT,
            "alert error",
            &format!(
                "Network '{}' is still used by: {}",
                name, row.members
            ),
        );
    }
    let path = state.root().join("@networks").join(format!("{}.json", name));
    if let Err(err) = fs::remove_file(&path) {
        drop(lock);
        return fragment(
            error_status(&HostctlError::io_error(err.to_string())),
            "alert error",
            &format!("Failed to remove network: {}", err),
        );
    }
    let _ = sync_root(state.root(), false).await;
    drop(lock);
    audit_ui(state.root(), &session, "network.delete", &name, "ok");
    fragment(StatusCode::OK, "alert ok", "Network removed")
}

fn collect_settings_template(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    new_token: Option<String>,
) -> Result<SettingsTemplate> {
    let config = load_host_config(state.root())?;
    let token_rows: Vec<TokenRow> = list_tokens(state.root())
        .unwrap_or_default()
        .into_iter()
        .map(|t| TokenRow {
            id: t.id,
            label: t.label,
            scopes: t.scopes.join(", "),
            created_at: t.created_at,
            last_used_at: t.last_used_at.unwrap_or_else(|| "never".to_string()),
        })
        .collect();
    Ok(SettingsTemplate {
        layout: layout(session, "settings"),
        error,
        flash,
        acme_email: config.acme_email,
        acme_staging: config.acme_staging,
        caddy_image: config.caddy_image,
        caddy_memory_limit: config.caddy_memory_limit,
        release_retention: config.release_retention,
        static_retention: config.static_retention,
        max_upload_mb: config.max_upload_mb,
        idle_timeout_secs: config.ui.idle_timeout_secs,
        session_ttl_secs: config.ui.session_ttl_secs,
        public_enabled: config.ui.public_exposure.enabled,
        public_domain: config.ui.public_exposure.domain.unwrap_or_default(),
        public_allowed_cidrs: config.ui.public_exposure.allowed_cidrs.join("\n"),
        setup_panel_url: config.setup.panel_url.clone(),
        setup_deploy_token_set: !config.setup.deploy_token.is_empty(),
        setup_ssh_host: config.setup.ssh_host.clone(),
        setup_ssh_user: config.setup.ssh_user.clone(),
        setup_ssh_key_set: !config.setup.ssh_key.is_empty(),
        setup_hostctl_user: config.setup.hostctl_user.clone(),
        setup_hostctl_root: config.setup.hostctl_root.clone(),
        setup_runtime: config.runtime.kind.as_str().to_string(),
        setup_version: config.setup.version.clone(),
        setup_rust_log: config.setup.rust_log.clone(),
        tokens: token_rows,
        new_token,
    })
}

async fn render_settings(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    new_token: Option<String>,
    status: StatusCode,
) -> Response {
    match collect_settings_template(state, session, error, flash, new_token) {
        Ok(template) => render_status(status, &template),
        Err(err) => error_page(error_status(&err), &err.to_string()),
    }
}

pub async fn settings_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_settings(&state, &session, None, query.flash, None, StatusCode::OK).await
}

fn parse_u32(form: &HashMap<String, String>, key: &str, label: &str) -> Result<u32> {
    form.get(key)
        .ok_or_else(|| HostctlError::validation(format!("Missing field '{}'", key)))?
        .trim()
        .parse::<u32>()
        .map_err(|_| HostctlError::validation(format!("{} must be a non-negative integer", label)))
}

pub async fn settings_update_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "update settings") {
        Ok(lock) => lock,
        Err(err) => {
            return render_settings(
                &state,
                &session,
                Some(err.to_string()),
                None,
                None,
                error_status(&err),
            )
            .await
        }
    };
    let result: Result<(String, bool)> = (|| {
        let mut config = load_host_config(state.root())?;
        let old_public = serde_json::to_value(&config.ui.public_exposure).unwrap_or_default();
        config.acme_email = form
            .get("acme_email")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        config.acme_staging = form_bool(&form, "acme_staging");
        if let Some(v) = form.get("caddy_image") {
            config.caddy_image = v.trim().to_string();
        }
        if let Some(v) = form.get("caddy_memory_limit") {
            config.caddy_memory_limit = v.trim().to_string();
        }
        config.release_retention = parse_u32(&form, "release_retention", "Release retention")?;
        config.static_retention = parse_u32(&form, "static_retention", "Static retention")?;
        config.max_upload_mb = parse_u32(&form, "max_upload_mb", "Max upload")?;
        config.ui.idle_timeout_secs =
            parse_u32(&form, "idle_timeout_secs", "Idle timeout")?;
        config.ui.session_ttl_secs = parse_u32(&form, "session_ttl_secs", "Session TTL")?;

        let enabled = form_bool(&form, "public_enabled");
        let domain = form
            .get("public_domain")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let cidrs: Vec<String> = form
            .get("public_allowed_cidrs")
            .map(|raw| {
                raw.split(|c| c == '\n' || c == ',')
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        config.ui.public_exposure = PublicExposureConfig {
            enabled,
            domain,
            allowed_cidrs: cidrs,
        };
        crate::web::sync::validate_config_conflicts(state.root(), &config)?;
        save_host_config(state.root(), &config)?;
        let new_public = serde_json::to_value(&config.ui.public_exposure).unwrap_or_default();
        Ok(("host.json".to_string(), old_public != new_public))
    })();
    match result {
        Ok((target, public_changed)) => {
            let sync_res = sync_root(state.root(), false).await;
            drop(lock);
            audit_ui(state.root(), &session, "settings.update", &target, "ok");
            let mut flash = "Settings saved".to_string();
            if public_changed {
                let target = state.root().to_path_buf();
                match reload_routes(&target).await {
                    Ok(()) => flash.push_str("; routes reloaded"),
                    Err(err) => flash.push_str(&format!("; routes reload failed: {}", err)),
                }
            } else if let Err(err) = sync_res {
                flash.push_str(&format!("; registry sync failed: {}", err));
            }
            render_settings(
                &state,
                &session,
                None,
                Some(flash),
                None,
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            drop(lock);
            audit_ui(state.root(), &session, "settings.update", "host.json", "failure");
            let status = error_status(&err);
            render_settings(&state, &session, Some(err.to_string()), None, None, status).await
        }
    }
}

pub async fn settings_setup_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "update setup settings") {
        Ok(lock) => lock,
        Err(err) => {
            return render_settings(
                &state,
                &session,
                Some(err.to_string()),
                None,
                None,
                error_status(&err),
            )
            .await
        }
    };
    let result: Result<()> = (|| {
        let mut config = load_host_config(state.root())?;
        let get_trim = |key: &str| -> Option<String> {
            form.get(key).map(|v| v.trim().to_string())
        };

        if let Some(email) = get_trim("acme_email") {
            if !email.is_empty() {
                config.acme_email = email;
            }
        }
        if let Some(v) = get_trim("setup_panel_url") {
            config.setup.panel_url = v;
        }
        let deploy_token = form.get("setup_deploy_token").map(|v| v.trim().to_string()).unwrap_or_default();
        if form_bool(&form, "setup_deploy_token_clear") {
            config.setup.deploy_token.clear();
        } else if !deploy_token.is_empty() && deploy_token != "••••" {
            config.setup.deploy_token = deploy_token;
        }
        if let Some(v) = get_trim("setup_ssh_host") {
            config.setup.ssh_host = v;
        }
        if let Some(v) = get_trim("setup_ssh_user") {
            config.setup.ssh_user = v;
        }
        let ssh_key = form
            .get("setup_ssh_key")
            .map(|v| v.replace("\r\n", "\n"))
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        if form_bool(&form, "setup_ssh_key_clear") {
            config.setup.ssh_key.clear();
        } else if !ssh_key.is_empty() && ssh_key != "••••" {
            config.setup.ssh_key = ssh_key;
        }
        if let Some(v) = get_trim("setup_hostctl_user") {
            config.setup.hostctl_user = v;
        }
        if let Some(v) = get_trim("setup_hostctl_root") {
            config.setup.hostctl_root = v;
        }
        if let Some(runtime) = get_trim("setup_runtime") {
            if !runtime.is_empty() {
                config.runtime.kind = match runtime.as_str() {
                    "podman" => crate::runtime::RuntimeKind::Podman,
                    "docker" => crate::runtime::RuntimeKind::Docker,
                    other => {
                        return Err(HostctlError::validation(format!(
                            "Unsupported runtime '{}' (expected podman or docker)",
                            other
                        )))
                    }
                };
            }
        }
        if let Some(v) = get_trim("setup_version") {
            config.setup.version = v;
        }
        if let Some(v) = form.get("setup_rust_log") {
            config.setup.rust_log = v.trim().to_string();
        }

        config.validate()?;
        crate::web::sync::validate_config_conflicts(state.root(), &config)?;
        save_host_config(state.root(), &config)?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            let sync_res = sync_root(state.root(), false).await;
            drop(lock);
            audit_ui(state.root(), &session, "settings.setup.update", "host.json", "ok");
            let mut flash = "Setup settings saved".to_string();
            if let Err(err) = sync_res {
                flash.push_str(&format!("; registry sync failed: {}", err));
            }
            render_settings(
                &state,
                &session,
                None,
                Some(flash),
                None,
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            drop(lock);
            audit_ui(state.root(), &session, "settings.setup.update", "host.json", "failure");
            let status = error_status(&err);
            render_settings(&state, &session, Some(err.to_string()), None, None, status).await
        }
    }
}

pub async fn settings_password_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let current = form
        .get("current_password")
        .cloned()
        .unwrap_or_default();
    let new_password = form
        .get("new_password")
        .cloned()
        .unwrap_or_default();
    let confirm = form
        .get("confirm_password")
        .cloned()
        .unwrap_or_default();

    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "change admin password") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_settings(
                &state,
                &session,
                Some(err.to_string()),
                None,
                None,
                status,
            )
            .await;
        }
    };

    let root = state.root().to_path_buf();
    let username = session.username.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<()> {
        if current.is_empty() {
            return Err(HostctlError::validation("Current password is required"));
        }
        if new_password != confirm {
            return Err(HostctlError::validation(
                "New password and confirmation do not match",
            ));
        }
        if !verify_user(&root, &username, &current)? {
            return Err(HostctlError::validation("Current password is incorrect"));
        }
        set_password(&root, &username, &new_password)
    })
    .await
    .unwrap_or_else(|e| {
        Err(HostctlError::io_error(format!(
            "Password change task failed: {}",
            e
        )))
    });
    drop(lock);

    match result {
        Ok(()) => {
            audit_ui(
                state.root(),
                &session,
                "auth.password",
                &session.username,
                "ok",
            );
            redirect_flash("/settings", "Admin password updated")
        }
        Err(err) => {
            audit_ui(
                state.root(),
                &session,
                "auth.password",
                &session.username,
                "failure",
            );
            let status = error_status(&err);
            render_settings(
                &state,
                &session,
                Some(err.to_string()),
                None,
                None,
                status,
            )
            .await
        }
    }
}

pub async fn settings_token_create_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "create token") {
        Ok(lock) => lock,
        Err(err) => {
            return render_settings(
                &state,
                &session,
                Some(err.to_string()),
                None,
                None,
                error_status(&err),
            )
            .await
        }
    };
    let result: Result<(String, String, String)> = (|| {
        let label = form.get("label").map(|s| s.trim()).unwrap_or("");
        let apps = form.get("apps").map(|s| s.as_str()).unwrap_or("*");
        let scopes = scopes_for_apps(apps)?;
        let (record, plaintext) = create_token(state.root(), label, scopes)?;
        Ok((record.id, record.label, plaintext))
    })();
    drop(lock);
    match result {
        Ok((id, label, plaintext)) => {
            audit_ui(state.root(), &session, "token.create", &id, "ok");
            let _ = label;
            render_settings(
                &state,
                &session,
                None,
                Some("Token created; copy it now — it will not be shown again".to_string()),
                Some(plaintext),
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            audit_ui(state.root(), &session, "token.create", "token", "failure");
            let status = error_status(&err);
            render_settings(&state, &session, Some(err.to_string()), None, None, status).await
        }
    }
}

pub async fn settings_token_revoke_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "revoke token") {
        Ok(lock) => lock,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };
    let result = revoke_token(state.root(), &id);
    drop(lock);
    match result {
        Ok(record) => {
            audit_ui(state.root(), &session, "token.revoke", &record.id, "ok");
            redirect_flash("/settings", "Token revoked")
        }
        Err(err) => {
            audit_ui(state.root(), &session, "token.revoke", &id, "failure");
            let status = error_status(&err);
            render_settings(&state, &session, Some(err.to_string()), None, None, status).await
        }
    }
}
