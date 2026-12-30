//! Dashboard and Apps handlers (SSR + HTMX partials, SPEC-08 Section 3).

use std::collections::HashMap;
use std::fs;

use axum::extract::{Form, FromRequest, Multipart, Path as AxumPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use crate::core::config::{
    load_host_config, AppConfig, AppType, DatabaseConfig, DatabaseEngine, HealthConfig,
    NetworkAttachment, ResourceLimits, StaticAppManifest, SubpathConfig, WebServiceManifest,
    WwwRedirect, MANIFEST_SCHEMA_VERSION,
};
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic};
use crate::deploy::resolve_current_release;
use crate::deploy::{
    load_service_history, ServiceDeployResult, ServiceDeployTiming, ServiceDeployer,
    ServiceRollbackResult, StaticDeployer,
};
use crate::discovery::{validate_conflicts, DiscoveryManager};
use crate::networking::ports::load_ports;
use crate::manifest::validate_name;
use crate::runtime::{
    ContainerRuntimeCli, RealContainerRuntimeCli, RealSystemdUserCli, SystemdUserCli,
};
use crate::security::session::Session;
use crate::web::assets::asset_urls;
use crate::web::env::{env_file_path, merge_updates, parse_env, read_env, render_env, validate_env_entry, write_env};
use crate::web::handlers::{
    audit_ui, csrf_valid, error_page, error_status, form_bool, fragment, layout, redirect_flash,
    render, render_status, split_csv, try_lock, FlashQuery,
};
use crate::web::metrics::{collect_health_cards, collect_mail_cards, collect_metrics};
use crate::web::state::AppState;
use crate::web::sync::sync_root;
use crate::web::templates::{
    AppDetailTemplate, AppNewTemplate, AppView, AppsListTemplate, DashboardTemplate, EnvEditorTemplate,
    EnvRow, MetricsPartialTemplate, ReleaseRow, ServiceRow, StaticRow,
};
use crate::web::upload::{deploy_static_upload, receive_multipart};

/// Resolve a manifest by name, preferring `@statics` then `@web-services`.
enum ManifestKind {
    Static(StaticAppManifest),
    Service(WebServiceManifest),
}

fn load_manifest(root: &std::path::Path, name: &str) -> Result<ManifestKind> {
    validate_name(name)?;
    let static_path = root.join("@statics").join(name).join("app.json");
    if static_path.is_file() {
        let content = fs::read_to_string(&static_path).map_err(|e| {
            HostctlError::io_error(format!("Failed to read {}: {}", static_path.display(), e))
        })?;
        let manifest: StaticAppManifest = serde_json::from_str(&content)
            .map_err(|e| HostctlError::validation(format!("Invalid static manifest: {}", e)))?;
        manifest.validate_syntax()?;
        return Ok(ManifestKind::Static(manifest));
    }
    let service_path = root.join("@web-services").join(name).join("app.json");
    if service_path.is_file() {
        let content = fs::read_to_string(&service_path).map_err(|e| {
            HostctlError::io_error(format!("Failed to read {}: {}", service_path.display(), e))
        })?;
        let manifest: WebServiceManifest = serde_json::from_str(&content)
            .map_err(|e| HostctlError::validation(format!("Invalid service manifest: {}", e)))?;
        manifest.validate_syntax()?;
        return Ok(ManifestKind::Service(manifest));
    }
    Err(HostctlError::not_found(format!(
        "App '{}' not found under @statics or @web-services",
        name
    )))
}

fn www_redirect_str(value: &WwwRedirect) -> String {
    match value {
        WwwRedirect::None => "none",
        WwwRedirect::ToApex => "to-apex",
        WwwRedirect::ToWww => "to-www",
    }
    .to_string()
}

fn parse_www_redirect(raw: &str) -> Result<WwwRedirect> {
    match raw.trim() {
        "none" | "" => Ok(WwwRedirect::None),
        "to-apex" => Ok(WwwRedirect::ToApex),
        "to-www" => Ok(WwwRedirect::ToWww),
        other => Err(HostctlError::validation(format!(
            "Invalid wwwRedirect '{}'",
            other
        ))),
    }
}

fn list_releases(app_dir: &std::path::Path) -> Vec<String> {
    let releases_dir = app_dir.join("releases");
    let Ok(entries) = fs::read_dir(&releases_dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let meta = fs::symlink_metadata(e.path()).ok()?;
            if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    ids.sort();
    ids
}

fn status_from_err(err: &HostctlError) -> StatusCode {
    error_status(err)
}

async fn run_service_deploy(
    state: &AppState,
    name: &str,
    tag: Option<&str>,
    dry_run: bool,
) -> Result<ServiceDeployResult> {
    let root = state.root().to_path_buf();
    let config = state.load_config()?;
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
    ServiceDeployer::deploy(
        &root,
        name,
        tag,
        &config,
        runtime,
        systemd,
        &systemd_user_dir,
        dry_run,
    )
    .await
}

async fn run_service_rollback(
    state: &AppState,
    name: &str,
    target: Option<&str>,
    dry_run: bool,
) -> Result<ServiceRollbackResult> {
    let root = state.root().to_path_buf();
    let config = state.load_config()?;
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
    let timing = ServiceDeployTiming::default();
    ServiceDeployer::rollback(
        &root,
        name,
        target,
        &config,
        runtime,
        systemd,
        &systemd_user_dir,
        dry_run,
        &timing,
    )
    .await
}

async fn render_detail(
    state: &AppState,
    session: &Session,
    name: &str,
    error: Option<String>,
    flash: Option<String>,
    status: StatusCode,
) -> Response {
    let kind = match load_manifest(state.root(), name) {
        Ok(kind) => kind,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };
    let (app_view, releases, current_release) = match kind {
        ManifestKind::Static(manifest) => {
            let app_dir = state.root().join("@statics").join(name);
            let current = resolve_current_release(&app_dir).ok().flatten();
            let releases: Vec<ReleaseRow> = list_releases(&app_dir)
                .into_iter()
                .map(|id| ReleaseRow {
                    current: current.as_deref() == Some(id.as_str()),
                    id,
                })
                .collect();
            let view = AppView {
                name: manifest.base.name.clone(),
                kind_label: "static".to_string(),
                enabled: manifest.base.enabled.to_string(),
                domains: manifest.domains.join(", "),
                static_app: true,
                root: manifest.root.clone(),
                index: manifest.index.clone(),
                www_redirect: www_redirect_str(&manifest.www_redirect),
                spa: manifest.spa,
                compression: manifest.compression,
                image: String::new(),
                internal_port: 0,
                memory: String::new(),
                cpus: String::new(),
                health_path: String::new(),
                env_file: String::new(),
            };
            (
                view,
                releases,
                current.unwrap_or_else(|| "none".to_string()),
            )
        }
        ManifestKind::Service(manifest) => {
            let resources = manifest.resources.clone().unwrap_or_default();
            let health_path = manifest
                .health
                .as_ref()
                .map(|h| h.path.clone())
                .unwrap_or_default();
            let current_release = manifest.image.clone();
            let releases: Vec<ReleaseRow> = load_service_history(state.root(), name)
                .unwrap_or_default()
                .into_iter()
                .filter(|record| record.status == "healthy")
                .map(|record| ReleaseRow {
                    current: record.tag_or_digest == manifest.image,
                    id: record.tag_or_digest,
                })
                .collect();
            let view = AppView {
                name: manifest.base.name.clone(),
                kind_label: "service".to_string(),
                enabled: manifest.base.enabled.to_string(),
                domains: manifest.domains.join(", "),
                static_app: false,
                root: String::new(),
                index: String::new(),
                www_redirect: "none".to_string(),
                spa: false,
                compression: manifest.compression,
                image: manifest.image.clone(),
                internal_port: manifest.internal_port,
                memory: resources.memory,
                cpus: format!("{}", resources.cpus),
                health_path,
                env_file: manifest.env_file.clone(),
            };
            (view, releases, current_release)
        }
    };
    let template = AppDetailTemplate {
        layout: layout(session, "apps"),
        app: app_view,
        error,
        flash,
        current_release,
        releases,
    };
    render_status(status, &template)
}

pub async fn dashboard(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let root = state.root().to_path_buf();
    let host = load_host_config(&root).unwrap_or_default();
    let (metrics, cards, mail_servers) = tokio::task::spawn_blocking(move || {
        let runtime = host.runtime.resolve();
        let metrics = collect_metrics(&runtime);
        let cards = collect_health_cards(&root, &host);
        let mail_servers = collect_mail_cards(&root);
        (metrics, cards, mail_servers)
    })
    .await
    .unwrap_or_else(|_| {
        (
            Default::default(),
            (Vec::new(), Vec::new(), Default::default()),
            Vec::new(),
        )
    });
    let template = DashboardTemplate {
        layout: layout(&session, "dashboard"),
        metrics,
        services: cards.0,
        databases: cards.1,
        mail_servers,
        caddy: cards.2,
        error: None,
    };
    render(&template)
}

pub async fn metrics_partial(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let runtime = state
        .load_config()
        .map(|host| host.runtime.resolve())
        .unwrap_or_else(|_| crate::runtime::Runtime::podman());
    let metrics = tokio::task::spawn_blocking(move || collect_metrics(&runtime))
        .await
        .unwrap_or_default();
    let template = MetricsPartialTemplate {
        layout: layout(&session, "dashboard"),
        metrics,
    };
    render(&template)
}

pub async fn apps_list(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    let discovered = match DiscoveryManager::scan(state.root()) {
        Ok(d) => d,
        Err(err) => {
            return render_status(
                error_status(&err),
                &AppsListTemplate {
                    layout: layout(&session, "apps"),
                    statics: Vec::new(),
                    services: Vec::new(),
                    error: Some(err.to_string()),
                    flash: query.flash,
                },
            )
        }
    };
    let statics: Vec<StaticRow> = discovered
        .statics
        .iter()
        .map(|app| StaticRow {
            name: app.base.name.clone(),
            enabled: app.base.enabled,
            domains: app.domains.join(", "),
        })
        .collect();
    let services: Vec<ServiceRow> = discovered
        .services
        .iter()
        .map(|svc| ServiceRow {
            name: svc.base.name.clone(),
            enabled: svc.base.enabled,
            domains: svc.domains.join(", "),
            image: svc.image.clone(),
        })
        .collect();
    let template = AppsListTemplate {
        layout: layout(&session, "apps"),
        statics,
        services,
        error: None,
        flash: query.flash,
    };
    render(&template)
}

pub async fn app_new_get(
    State(_state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let template = AppNewTemplate {
        layout: layout(&session, "apps"),
        error: None,
        kind: "static".to_string(),
        name: String::new(),
        enabled: "true".to_string(),
        domains: String::new(),
        env: String::new(),
        root: ".".to_string(),
        index: "index.html".to_string(),
        www_redirect: "none".to_string(),
        spa: false,
        compression: true,
        headers: String::new(),
        subpaths: String::new(),
        image: String::new(),
        internal_port: 3000,
        websocket: false,
        networks: String::new(),
        database_engine: String::new(),
        database_name: String::new(),
        health_path: "/health".to_string(),
        health_interval_secs: 30,
        health_timeout_secs: 5,
        health_startup_timeout_secs: 90,
        memory: "192m".to_string(),
        cpus: "0.5".to_string(),
        publish_host_port: false,
        publish_bind: "127.0.0.1".to_string(),
        env_file: "deployment.env".to_string(),
    };
    render(&template)
}

fn new_form_template(
    session: &Session,
    error: String,
    form: &HashMap<String, String>,
) -> AppNewTemplate {
    let get = |key: &str, default: &str| {
        form.get(key)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    };
    let enabled = match get("enabled", "true").trim().to_ascii_lowercase().as_str() {
        "false" | "0" | "off" | "no" => "false",
        _ => "true",
    }
    .to_string();
    let www_redirect = match get("www_redirect", "none").trim() {
        "to-apex" => "to-apex",
        "to-www" => "to-www",
        _ => "none",
    }
    .to_string();
    let database_engine = match get("database_engine", "").trim().to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => "postgres",
        "mariadb" | "mysql" => "mariadb",
        _ => "",
    }
    .to_string();
    let publish_bind = if get("publish_bind", "127.0.0.1").trim() == "0.0.0.0" {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    }
    .to_string();
    AppNewTemplate {
        layout: layout(session, "apps"),
        error: Some(error),
        kind: get("app_type", "static"),
        name: get("name", ""),
        enabled,
        domains: get("domains", ""),
        // Never echo submitted env values back into HTML.
        env: String::new(),
        root: get("root", "."),
        index: get("index", "index.html"),
        www_redirect,
        spa: form_bool(form, "spa"),
        compression: form_bool(form, "compression"),
        headers: get("headers", ""),
        subpaths: get("subpaths", ""),
        image: get("image", ""),
        internal_port: form
            .get("internal_port")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(3000),
        websocket: form_bool(form, "websocket"),
        networks: get("networks", ""),
        database_engine,
        database_name: get("database_name", ""),
        health_path: get("health_path", "/health"),
        health_interval_secs: form
            .get("health_interval_secs")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(30),
        health_timeout_secs: form
            .get("health_timeout_secs")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(5),
        health_startup_timeout_secs: form
            .get("health_startup_timeout_secs")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(90),
        memory: get("memory", "192m"),
        cpus: get("cpus", "0.5"),
        publish_host_port: form_bool(form, "publish_host_port"),
        publish_bind,
        env_file: get("env_file", "deployment.env"),
    }
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split(|c| c == ',' || c == '\n' || c == '\r')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn parse_headers_field(raw: &str) -> Result<HashMap<String, String>> {
    let mut headers = HashMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(HostctlError::validation(format!(
                "Invalid header on line {}: expected 'Name: Value'",
                idx + 1
            )));
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            return Err(HostctlError::validation(format!(
                "Invalid header on line {}: header name is empty",
                idx + 1
            )));
        }
        if headers.contains_key(name) {
            return Err(HostctlError::validation(format!(
                "Duplicate header name '{}'",
                name
            )));
        }
        headers.insert(name.to_string(), value.to_string());
    }
    Ok(headers)
}

fn parse_subpaths_field(raw: &str) -> Result<Vec<SubpathConfig>> {
    let mut subpaths = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((path, rest)) = line.split_once('=') else {
            return Err(HostctlError::validation(format!(
                "Invalid subpath on line {}: expected '/path=service[,stripPrefix][,websocket]'",
                idx + 1
            )));
        };
        let path = path.trim();
        let mut parts = rest.split(',').map(|s| s.trim());
        let service = parts.next().unwrap_or("").trim();
        if path.is_empty() || service.is_empty() {
            return Err(HostctlError::validation(format!(
                "Invalid subpath on line {}: path and service are required",
                idx + 1
            )));
        }
        let mut strip_prefix = false;
        let mut websocket = false;
        for flag in parts.filter(|part| !part.is_empty()) {
            match flag.to_ascii_lowercase().as_str() {
                "stripprefix" | "strip-prefix" | "strip_prefix" | "strip" => {
                    strip_prefix = true
                }
                "websocket" | "ws" => websocket = true,
                other => {
                    return Err(HostctlError::validation(format!(
                        "Unknown subpath flag '{}' on line {} (expected stripPrefix or websocket)",
                        other,
                        idx + 1
                    )));
                }
            }
        }
        subpaths.push(SubpathConfig {
            path: path.to_string(),
            service: service.to_string(),
            strip_prefix,
            websocket,
        });
    }
    Ok(subpaths)
}

fn parse_networks_field(raw: &str) -> Vec<NetworkAttachment> {
    let mut networks = Vec::new();
    for line in raw.lines() {
        for item in line.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let (name, alias) = match item.split_once('=') {
                Some((name, alias)) => (name.trim(), {
                    let alias = alias.trim();
                    if alias.is_empty() {
                        None
                    } else {
                        Some(alias.to_string())
                    }
                }),
                None => (item, None),
            };
            if !name.is_empty() {
                networks.push(NetworkAttachment {
                    name: name.to_string(),
                    alias,
                });
            }
        }
    }
    networks
}

fn parse_database_config(
    engine_raw: &str,
    db_name_raw: &str,
    app_name: &str,
) -> Result<Option<DatabaseConfig>> {
    let engine = match engine_raw.trim().to_ascii_lowercase().as_str() {
        "" | "none" => return Ok(None),
        "postgres" | "postgresql" => DatabaseEngine::Postgres,
        "mariadb" | "mysql" => DatabaseEngine::MariaDB,
        other => {
            return Err(HostctlError::validation(format!(
                "Unsupported database engine '{}' (expected postgres or mariadb)",
                other
            )));
        }
    };
    let db_name = db_name_raw.trim();
    let name = if db_name.is_empty() {
        format!("{}_db", app_name.replace('-', "_"))
    } else {
        db_name.to_string()
    };
    Ok(Some(DatabaseConfig { engine, name }))
}

fn parse_u32_form(form: &HashMap<String, String>, key: &str, default: u32) -> Result<u32> {
    match form.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(raw) => raw
            .parse::<u32>()
            .map_err(|_| HostctlError::validation(format!("{} must be an unsigned integer", key))),
        None => Ok(default),
    }
}

pub async fn app_new_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "create app") {
        Ok(lock) => lock,
        Err(err) => {
            return render_status(
                error_status(&err),
                &new_form_template(&session, err.to_string(), &form),
            )
        }
    };
    match create_app(&state, &form).await {
        Ok(name) => {
            audit_ui(state.root(), &session, "app.create", &name, "ok");
            drop(lock);
            redirect_flash(&format!("/apps/{}", name), "App created")
        }
        Err(err) => {
            audit_ui(
                state.root(),
                &session,
                "app.create",
                form.get("name").map(|s| s.as_str()).unwrap_or(""),
                "failure",
            );
            drop(lock);
            render_status(
                error_status(&err),
                &new_form_template(&session, err.to_string(), &form),
            )
        }
    }
}

async fn create_app(state: &AppState, form: &HashMap<String, String>) -> Result<String> {
    let root = state.root();
    let name = form.get("name").map(|s| s.trim()).unwrap_or("");
    validate_name(name)?;
    let kind = form.get("app_type").map(|s| s.as_str()).unwrap_or("static");
    let domains = split_list(form.get("domains").map(|s| s.as_str()).unwrap_or(""));
    let env_raw = form.get("env").map(|s| s.as_str()).unwrap_or("");
    let env_entries = parse_env(env_raw);
    for (key, value) in &env_entries {
        validate_env_entry(key, value)?;
    }
    let enabled = match form
        .get("enabled")
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "true".to_string())
        .as_str()
    {
        "true" | "1" | "on" | "yes" => true,
        "false" | "0" | "off" | "no" => false,
        other => {
            return Err(HostctlError::validation(format!(
                "Invalid enabled value '{}' (expected true or false)",
                other
            )))
        }
    };

    if root.join("@statics").join(name).exists() || root.join("@web-services").join(name).exists() {
        return Err(HostctlError::already_exists(format!(
            "App '{}' already exists",
            name
        )));
    }

    let discovered = DiscoveryManager::scan(root)?;
    let ports = load_ports(root)?;

    if kind == "service" {
        let image = form
            .get("image")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| HostctlError::validation("image is required for a web service"))?;
        let internal_port: u16 = form
            .get("internal_port")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| HostctlError::validation("internal_port is required"))?
            .parse()
            .map_err(|_| HostctlError::validation("internal_port must be 1..=65535"))?;
        if internal_port == 0 {
            return Err(HostctlError::validation("internal_port must be 1..=65535"));
        }
        let mut networks = parse_networks_field(form.get("networks").map(|s| s.as_str()).unwrap_or(""));
        if networks.is_empty() {
            networks = vec![NetworkAttachment {
                name: if domains.is_empty() {
                    "internal".to_string()
                } else {
                    "public-web".to_string()
                },
                alias: None,
            }];
        }
        let headers = parse_headers_field(form.get("headers").map(|s| s.as_str()).unwrap_or(""))?;
        let database = parse_database_config(
            form.get("database_engine").map(|s| s.as_str()).unwrap_or(""),
            form.get("database_name").map(|s| s.as_str()).unwrap_or(""),
            name,
        )?;
        let health_path = form
            .get("health_path")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "/health".to_string());
        let health = if health_path.is_empty() {
            None
        } else {
            Some(HealthConfig {
                path: health_path,
                interval_secs: parse_u32_form(form, "health_interval_secs", 30)?,
                timeout_secs: parse_u32_form(form, "health_timeout_secs", 5)?,
                startup_timeout_secs: parse_u32_form(form, "health_startup_timeout_secs", 90)?,
            })
        };
        let memory = form
            .get("memory")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("192m")
            .to_string();
        let cpus_raw = form
            .get("cpus")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("0.5");
        let cpus: f32 = cpus_raw
            .parse()
            .map_err(|_| HostctlError::validation("cpus must be a number"))?;
        let publish_bind = form
            .get("publish_bind")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1")
            .to_string();
        let env_file = form
            .get("env_file")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("deployment.env")
            .to_string();
        let manifest = WebServiceManifest {
            base: AppConfig {
                schema_version: MANIFEST_SCHEMA_VERSION,
                name: name.to_string(),
                app_type: AppType::Service,
                enabled,
            },
            domains,
            image,
            internal_port,
            protocol: "http".to_string(),
            websocket: form_bool(form, "websocket"),
            compression: form_bool(form, "compression"),
            headers,
            networks,
            database,
            health,
            resources: Some(ResourceLimits { memory, cpus }),
            publish_host_port: form_bool(form, "publish_host_port"),
            publish_bind,
            env_file,
        };
        let network_names: Vec<String> = discovered
            .networks
            .iter()
            .map(|n| n.name.clone())
            .collect();
        let engines: Vec<DatabaseEngine> = discovered
            .databases
            .iter()
            .filter(|d| d.base.enabled)
            .map(|d| d.engine)
            .collect();
        manifest.validate(&network_names, &engines)?;

        // Validate candidate state (duplicate names/domains, mail ports, ...)
        // before writing anything to disk.
        let mut candidate = discovered;
        candidate.services.push(manifest.clone());
        validate_conflicts(&candidate, ports.as_ref())?;

        let dir = root.join("@web-services").join(name);
        ensure_dir_default(&dir)?;
        let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
        json.push(b'\n');
        write_atomic(&dir.join("app.json"), &json)?;
        if !env_entries.is_empty() {
            write_env(&dir.join(&manifest.env_file), &render_env(&env_entries))?;
        }
    } else if kind == "static" {
        let root_path = form
            .get("root")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(".")
            .to_string();
        let index = form
            .get("index")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("index.html")
            .to_string();
        let www_redirect = parse_www_redirect(
            form.get("www_redirect").map(|s| s.as_str()).unwrap_or("none"),
        )?;
        let headers = parse_headers_field(form.get("headers").map(|s| s.as_str()).unwrap_or(""))?;
        let subpaths = parse_subpaths_field(form.get("subpaths").map(|s| s.as_str()).unwrap_or(""))?;
        let manifest = StaticAppManifest {
            base: AppConfig {
                schema_version: MANIFEST_SCHEMA_VERSION,
                name: name.to_string(),
                app_type: AppType::Static,
                enabled,
            },
            domains,
            www_redirect,
            root: root_path,
            index,
            spa: form_bool(form, "spa"),
            compression: form_bool(form, "compression"),
            headers,
            subpaths,
        };
        let service_names: Vec<String> = discovered
            .services
            .iter()
            .map(|s| s.base.name.clone())
            .collect();
        manifest.validate(&service_names)?;

        let mut candidate = discovered;
        candidate.statics.push(manifest.clone());
        validate_conflicts(&candidate, ports.as_ref())?;

        let dir = root.join("@statics").join(name);
        ensure_dir_default(&dir)?;
        let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
        json.push(b'\n');
        write_atomic(&dir.join("app.json"), &json)?;
        if !env_entries.is_empty() {
            write_env(&dir.join("deployment.env"), &render_env(&env_entries))?;
        }
    } else {
        return Err(HostctlError::validation(format!(
            "Unsupported app type '{}'",
            kind
        )));
    }

    sync_root(root, false).await?;
    Ok(name.to_string())
}

pub async fn app_detail_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_detail(
        &state,
        &session,
        &name,
        None,
        query.flash,
        StatusCode::OK,
    )
    .await
}

pub async fn app_update_put(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "update app") {
        Ok(lock) => lock,
        Err(err) => return fragment(error_status(&err), "alert error", &err.to_string()),
    };
    let result = update_app(&state, &name, &form).await;
    drop(lock);
    match result {
        Ok(()) => {
            audit_ui(state.root(), &session, "app.update", &name, "ok");
            fragment(StatusCode::OK, "alert ok", "Manifest saved")
        }
        Err(err) => {
            audit_ui(state.root(), &session, "app.update", &name, "failure");
            fragment(error_status(&err), "alert error", &err.to_string())
        }
    }
}

async fn update_app(state: &AppState, name: &str, form: &HashMap<String, String>) -> Result<()> {
    let root = state.root();
    let kind = load_manifest(root, name)?;
    let discovered = DiscoveryManager::scan(root)?;

    match kind {
        ManifestKind::Static(mut manifest) => {
            if let Some(enabled) = form.get("enabled") {
                manifest.base.enabled = enabled == "true";
            }
            if let Some(domains) = form.get("domains") {
                manifest.domains = split_csv(domains);
            }
            if let Some(root_path) = form.get("root") {
                manifest.root = root_path.trim().to_string();
            }
            if let Some(index) = form.get("index") {
                manifest.index = index.trim().to_string();
            }
            if let Some(redirect) = form.get("www_redirect") {
                manifest.www_redirect = parse_www_redirect(redirect)?;
            }
            manifest.spa = form_bool(form, "spa");
            manifest.compression = form_bool(form, "compression");
            let service_names: Vec<String> = discovered
                .services
                .iter()
                .map(|s| s.base.name.clone())
                .collect();
            manifest.validate(&service_names)?;
            let dir = root.join("@statics").join(name);
            let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
            json.push(b'\n');
            write_atomic(&dir.join("app.json"), &json)?;
        }
        ManifestKind::Service(mut manifest) => {
            if let Some(enabled) = form.get("enabled") {
                manifest.base.enabled = enabled == "true";
            }
            if let Some(domains) = form.get("domains") {
                manifest.domains = split_csv(domains);
            }
            if let Some(image) = form.get("image") {
                manifest.image = image.trim().to_string();
            }
            if let Some(port) = form.get("internal_port") {
                manifest.internal_port = port
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| HostctlError::validation("internal_port must be 1..=65535"))?;
            }
            if let Some(memory) = form.get("memory") {
                if let Some(res) = manifest.resources.as_mut() {
                    res.memory = memory.trim().to_string();
                } else {
                    let mut res = ResourceLimits::default();
                    res.memory = memory.trim().to_string();
                    manifest.resources = Some(res);
                }
            }
            if let Some(cpus) = form.get("cpus") {
                let value: f32 = cpus
                    .trim()
                    .parse()
                    .map_err(|_| HostctlError::validation("cpus must be a number"))?;
                if let Some(res) = manifest.resources.as_mut() {
                    res.cpus = value;
                } else {
                    let mut res = ResourceLimits::default();
                    res.cpus = value;
                    manifest.resources = Some(res);
                }
            }
            if let Some(path) = form.get("health_path") {
                let path = path.trim();
                if path.is_empty() {
                    manifest.health = None;
                } else if let Some(health) = manifest.health.as_mut() {
                    health.path = path.to_string();
                } else {
                    manifest.health = Some(HealthConfig {
                        path: path.to_string(),
                        interval_secs: 30,
                        timeout_secs: 5,
                        startup_timeout_secs: 90,
                    });
                }
            }
            if let Some(env_file) = form.get("env_file") {
                manifest.env_file = env_file.trim().to_string();
            }
            manifest.compression = form_bool(form, "compression");
            let network_names: Vec<String> = discovered
                .networks
                .iter()
                .map(|n| n.name.clone())
                .collect();
            let engines: Vec<crate::manifest::DatabaseEngine> = discovered
                .databases
                .iter()
                .filter(|d| d.base.enabled)
                .map(|d| d.engine)
                .collect();
            manifest.validate(&network_names, &engines)?;
            let dir = root.join("@web-services").join(name);
            let mut json = serde_json::to_vec_pretty(&manifest).map_err(HostctlError::json_error)?;
            json.push(b'\n');
            write_atomic(&dir.join("app.json"), &json)?;
        }
    }
    sync_root(root, false).await?;
    let _ = asset_urls();
    Ok(())
}

pub async fn app_rollback_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "rollback app") {
        Ok(lock) => lock,
        Err(err) => {
            return render_detail(
                &state,
                &session,
                &name,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
            .await
        }
    };
    let release = form
        .get("release")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let is_service = matches!(load_manifest(state.root(), &name), Ok(ManifestKind::Service(_)));

    if is_service {
        let result = run_service_rollback(&state, &name, release.as_deref(), false).await;
        drop(lock);
        return match result {
            Ok(result) => {
                let _ = sync_root(state.root(), false).await;
                audit_ui(state.root(), &session, "app.rollback", &name, "ok");
                redirect_flash(
                    &format!("/apps/{}", name),
                    &format!("Rolled back to image {}", result.image),
                )
            }
            Err(err) => {
                audit_ui(state.root(), &session, "app.rollback", &name, "failure");
                let status = status_from_err(&err);
                render_detail(&state, &session, &name, Some(err.to_string()), None, status).await
            }
        };
    }

    let root = state.root().to_path_buf();
    let app = name.clone();
    let result = tokio::task::spawn_blocking(move || {
        StaticDeployer::rollback_with_options(&root, &app, release.as_deref(), false)
    })
    .await
    .map_err(|e| HostctlError::io_error(format!("Rollback task failed: {}", e)))
    .and_then(|r| r);
    match result {
        Ok(result) => {
            let _ = sync_root(state.root(), false).await;
            drop(lock);
            audit_ui(state.root(), &session, "app.rollback", &name, "ok");
            redirect_flash(
                &format!("/apps/{}", name),
                &format!("Rolled back to release {}", result.current),
            )
        }
        Err(err) => {
            drop(lock);
            audit_ui(state.root(), &session, "app.rollback", &name, "failure");
            let status = status_from_err(&err);
            render_detail(&state, &session, &name, Some(err.to_string()), None, status).await
        }
    }
}

pub async fn app_action_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let action = form
        .get("action")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if !matches!(action.as_str(), "start" | "stop" | "restart") {
        return render_detail(
            &state,
            &session,
            &name,
            Some("Invalid action; expected start, stop, or restart".to_string()),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    match load_manifest(state.root(), &name) {
        Ok(ManifestKind::Service(_)) => {}
        Ok(ManifestKind::Static(_)) => {
            return render_detail(
                &state,
                &session,
                &name,
                Some("Static apps have no systemd unit to control".to_string()),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await
        }
        Err(err) => {
            let status = error_status(&err);
            return render_detail(&state, &session, &name, Some(err.to_string()), None, status).await;
        }
    }
    let _guard = state.begin_mutation();
    let unit = format!("hostctl-svc-{}.service", name);
    let action_cmd = action.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        crate::runtime::systemctl_user_action(&action_cmd, &unit)
    })
    .await;
    match outcome {
        Ok(Ok(())) => {
            audit_ui(state.root(), &session, &format!("app.{}", action), &name, "ok");
            redirect_flash(
                &format!("/apps/{}", name),
                &format!("Service {} requested", action),
            )
        }
        Ok(Err(err)) => {
            audit_ui(state.root(), &session, &format!("app.{}", action), &name, "failure");
            render_detail(
                &state,
                &session,
                &name,
                Some(err.to_string()),
                None,
                StatusCode::BAD_GATEWAY,
            )
            .await
        }
        Err(err) => render_detail(
            &state,
            &session,
            &name,
            Some(format!("Task join error: {}", err)),
            None,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await,
    }
}

pub async fn app_deploy_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    request: axum::extract::Request,
) -> Response {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let kind = match load_manifest(state.root(), &name) {
        Ok(kind) => kind,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };

    let headers = request.headers().clone();
    if matches!(kind, ManifestKind::Service(_)) {
        let form = match <Form<HashMap<String, String>> as FromRequest<AppState>>::from_request(
            request, &state,
        )
        .await
        {
            Ok(form) => form,
            Err(_) => {
                return render_detail(
                    &state,
                    &session,
                    &name,
                    Some("Invalid service deploy form".to_string()),
                    None,
                    StatusCode::BAD_REQUEST,
                )
                .await
            }
        };
        if !csrf_valid(&session, &headers, form.get("_csrf").map(String::as_str)) {
            audit_ui(state.root(), &session, "app.deploy", &name, "csrf_rejected");
            return fragment(
                StatusCode::FORBIDDEN,
                "alert error",
                "CSRF validation failed",
            );
        }
        let Some(tag) = form
            .get("tag")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            return render_detail(
                &state,
                &session,
                &name,
                Some("Image tag is required".to_string()),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await;
        };
        let _guard = state.begin_mutation();
        let lock = match try_lock(&state, "deploy service") {
            Ok(lock) => lock,
            Err(err) => {
                return render_detail(
                    &state,
                    &session,
                    &name,
                    Some(err.to_string()),
                    None,
                    error_status(&err),
                )
                .await
            }
        };
        let result = run_service_deploy(&state, &name, Some(tag.as_str()), false).await;
        drop(lock);
        return match result {
            Ok(result) => {
                let _ = sync_root(state.root(), false).await;
                audit_ui(state.root(), &session, "app.deploy", &name, "ok");
                redirect_flash(
                    &format!("/apps/{}", name),
                    &format!("Deployed image {}", result.image),
                )
            }
            Err(err) => {
                audit_ui(state.root(), &session, "app.deploy", &name, "failure");
                let status = error_status(&err);
                render_detail(
                    &state,
                    &session,
                    &name,
                    Some(err.to_string()),
                    None,
                    status,
                )
                .await
            }
        };
    }

    let headers = headers;
    if !content_type.starts_with("multipart/form-data") {
        return render_detail(
            &state,
            &session,
            &name,
            Some("Static apps require a multipart archive upload".to_string()),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let config = match state.load_config() {
        Ok(c) => c,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };
    let max_mb = config.max_upload_mb;
    let multipart = match <Multipart as FromRequest<AppState>>::from_request(request, &state).await {
        Ok(m) => m,
        Err(_) => {
            return render_detail(
                &state,
                &session,
                &name,
                Some("Invalid multipart upload".to_string()),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await
        }
    };
    let upload = match receive_multipart(multipart, max_mb).await {
        Ok(u) => u,
        Err(err) => {
            return render_detail(
                &state,
                &session,
                &name,
                Some(err.to_string()),
                None,
                error_status(&err),
            )
            .await
        }
    };
    if !csrf_valid(&session, &headers, upload.csrf.as_deref()) {
        audit_ui(state.root(), &session, "app.deploy", &name, "csrf_rejected");
        return fragment(
            StatusCode::FORBIDDEN,
            "alert error",
            "CSRF validation failed",
        );
    }
    let Some(path) = upload.path.as_deref() else {
        return render_detail(
            &state,
            &session,
            &name,
            Some("No archive file was uploaded".to_string()),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    };
    match deploy_static_upload(&state, &name, path, upload.tag.as_deref()).await {
        Ok(result) => {
            audit_ui(state.root(), &session, "app.deploy", &name, "ok");
            redirect_flash(
                &format!("/apps/{}", name),
                &format!("Deployed release {}", result.release),
            )
        }
        Err(err) => {
            audit_ui(state.root(), &session, "app.deploy", &name, "failure");
            let status = error_status(&err);
            render_detail(&state, &session, &name, Some(err.to_string()), None, status).await
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct RevealQuery {
    pub reveal: Option<String>,
}

pub async fn app_env_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<RevealQuery>,
) -> Response {
    let path = match env_file_path(state.root(), &name) {
        Ok(p) => p,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };
    let content = match read_env(&path) {
        Ok(c) => c,
        Err(err) => return error_page(error_status(&err), &err.to_string()),
    };
    let entries = parse_env(&content);

    if let Some(key) = query.reveal.as_deref() {
        if key.is_empty() || key.len() > 128 {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({ "error": "invalid key" })),
            )
                .into_response();
        }
        let Some((_, value)) = entries.iter().find(|(k, _)| k == key) else {
            return (
                StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({ "error": "key not found" })),
            )
                .into_response();
        };
        return axum::Json(serde_json::json!({ "key": key, "value": value })).into_response();
    }

    let rows: Vec<EnvRow> = entries
        .iter()
        .map(|(k, _)| EnvRow { key: k.clone() })
        .collect();
    // Raw panel lists keys only — secret values are never rendered into HTML.
    let raw_keys = entries
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let template = EnvEditorTemplate {
        layout: layout(&session, "apps"),
        app_name: name,
        entries: rows,
        raw: raw_keys,
        error: None,
        flash: None,
    };
    render(&template)
}

pub async fn app_env_put(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "update environment") {
        Ok(lock) => lock,
        Err(err) => return fragment(error_status(&err), "alert error", &err.to_string()),
    };
    let result: Result<()> = (|| {
        let path = env_file_path(state.root(), &name)?;
        let existing = parse_env(&read_env(&path)?);
        let mut updates: Vec<(String, String)> = Vec::new();
        for (field, value) in &form {
            if let Some(key) = field.strip_prefix("env:") {
                if !value.is_empty() && value != "••••" {
                    validate_env_entry(key, value)?;
                    updates.push((key.to_string(), value.clone()));
                }
            }
        }
        let merged = merge_updates(existing, updates)?;
        write_env(&path, &render_env(&merged))?;
        Ok(())
    })();
    drop(lock);
    match result {
        Ok(()) => {
            audit_ui(state.root(), &session, "env.update", &name, "ok");
            fragment(StatusCode::OK, "alert ok", "Environment saved")
        }
        Err(err) => {
            audit_ui(state.root(), &session, "env.update", &name, "failure");
            fragment(error_status(&err), "alert error", &err.to_string())
        }
    }
}


