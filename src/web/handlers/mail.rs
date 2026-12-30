//! Mail server handlers: list and install/update (SPEC-12, SPEC-08).

use std::collections::HashMap;

use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Extension;

use crate::core::errors::{HostctlError, Result};
use crate::mail::{
    build_mail_manifest, install_mail_server_with_dirs, list_mail_manifests, validate_mail_conflicts,
    MailDirs, MailInstallOptions, MailInstallResult, MailManifestSpec, RealMailRuntime,
};
use crate::manifest::MailTlsMode;
use crate::security::session::Session;
use crate::web::handlers::{
    audit_ui, error_status, form_bool, layout, redirect_flash, render_status, try_lock, FlashQuery,
};
use crate::web::state::AppState;
use crate::web::sync::sync_root;
use crate::web::templates::{MailRow, MailTemplate};

fn split_list(raw: &str) -> Vec<String> {
    raw.split(|c| c == ',' || c == '\n' || c == '\r')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn build_template(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    form: Option<&HashMap<String, String>>,
) -> MailTemplate {
    let (manifests, list_error) = match list_mail_manifests(state.root()) {
        Ok(list) => (list, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let rows: Vec<MailRow> = manifests
        .into_iter()
        .map(|m| MailRow {
            name: m.base.name,
            enabled: m.base.enabled,
            hostname: m.hostname,
            domains: m.domains.join(", "),
            engine: m.engine.as_str().to_string(),
            image: m.image,
            tls_mode: m.tls_mode.as_str().to_string(),
            managesieve: m.managesieve,
            trusted_proxies: m.trusted_proxies.join(", "),
        })
        .collect();
    let field = |key: &str, default: &str| -> String {
        form.and_then(|f| f.get(key))
            .cloned()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_string())
    };
    let tls_mode = match field("tls_mode", "keep").as_str() {
        "acme" => "acme".to_string(),
        "self-signed" => "self-signed".to_string(),
        _ => "keep".to_string(),
    };
    let managesieve = if field("managesieve", "true") == "false" {
        "false".to_string()
    } else {
        "true".to_string()
    };
    let dry_run = form
        .map(|f| form_bool(f, "dry_run"))
        .unwrap_or(false);
    MailTemplate {
        layout: layout(session, "mail"),
        error: error.or(list_error),
        flash,
        mail_servers: rows,
        form_name: field("name", ""),
        form_hostname: field("hostname", ""),
        form_domains: field("domains", ""),
        form_image: field("image", ""),
        form_tls_mode: tls_mode,
        form_managesieve: managesieve,
        form_trusted_proxies: field("trusted_proxies", ""),
        form_dry_run: dry_run,
    }
}

fn render_mail(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    form: Option<&HashMap<String, String>>,
    status: StatusCode,
) -> Response {
    let template = build_template(state, session, error, flash, form);
    render_status(status, &template)
}

pub async fn mail_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_mail(&state, &session, None, query.flash, None, StatusCode::OK)
}

pub async fn mail_install_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let name = form.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    let hostname = form
        .get("hostname")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let domains = split_list(form.get("domains").map(|s| s.as_str()).unwrap_or(""));
    let image = form
        .get("image")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let trusted_proxies = split_list(
        form.get("trusted_proxies")
            .map(|s| s.as_str())
            .unwrap_or(""),
    );
    let tls_raw = form
        .get("tls_mode")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "keep".to_string());
    let tls_mode = match tls_raw.as_str() {
        "keep" | "" => None,
        "acme" => Some(MailTlsMode::Acme),
        "self-signed" | "self_signed" => Some(MailTlsMode::SelfSigned),
        _ => {
            let err = HostctlError::validation(format!(
                "Invalid TLS mode '{}' (expected keep, acme, or self-signed)",
                tls_raw
            ));
            let status = error_status(&err);
            return render_mail(&state, &session, Some(err.to_string()), None, Some(&form), status);
        }
    };
    let managesieve = form
        .get("managesieve")
        .map(|_| form_bool(&form, "managesieve"));
    let dry_run = form_bool(&form, "dry_run");

    if !dry_run {
        let confirm = form.get("confirm").map(|s| s.trim()).unwrap_or("");
        if confirm != "install" {
            let err = HostctlError::confirmation_required(
                "Type 'install' to confirm mail server install/update",
            );
            let status = error_status(&err);
            return render_mail(&state, &session, Some(err.to_string()), None, Some(&form), status);
        }
    }

    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "install mail server") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_mail(
                &state,
                &session,
                Some(err.to_string()),
                None,
                Some(&form),
                status,
            );
        }
    };

    let spec = MailManifestSpec {
        name: name.clone(),
        hostname,
        domains,
        image,
        tls_mode,
        managesieve,
        trusted_proxies,
    };
    let install_result: Result<MailInstallResult> = (|| {
        let manifest = build_mail_manifest(state.root(), &spec)?;
        validate_mail_conflicts(state.root(), &manifest)?;
        let config = state.load_config()?;
        let options = MailInstallOptions { dry_run };
        let dirs = MailDirs {
            systemd_user_dir: state
                .inner
                .systemd_user_dir_override
                .clone()
                .unwrap_or_else(crate::database::timer::systemd_user_dir),
        };
        let run = |runtime: &dyn crate::mail::MailRuntime| {
            install_mail_server_with_dirs(
                state.root(),
                &config,
                &manifest,
                runtime,
                &options,
                &dirs,
            )
        };
        if let Some(runtime) = state.inner.mail_runtime_override.as_deref() {
            run(runtime)
        } else {
            let real = RealMailRuntime::new(config.runtime.resolve());
            run(&real)
        }
    })();

    let result: Result<MailInstallResult> = match install_result {
        Ok(res) if !res.dry_run => match sync_root(state.root(), false).await {
            Ok(_) => Ok(res),
            Err(err) => Err(err),
        },
        other => other,
    };
    drop(lock);

    match result {
        Ok(res) => {
            let message = if res.dry_run {
                format!(
                    "DRY RUN: would install mail server '{}' ({}) for {} hosting {} and start {}",
                    res.name,
                    res.engine,
                    res.hostname,
                    res.domains.join(", "),
                    res.unit
                )
            } else {
                format!(
                    "Installed mail server '{}' for {} hosting {} and started {}; config written to {}",
                    res.name,
                    res.hostname,
                    res.domains.join(", "),
                    res.unit,
                    res.config_path
                )
            };
            audit_ui(
                state.root(),
                &session,
                "mail.install",
                &res.name,
                if res.dry_run { "dry-run" } else { "ok" },
            );
            redirect_flash("/mail", &message)
        }
        Err(err) => {
            audit_ui(
                state.root(),
                &session,
                "mail.install",
                if name.is_empty() { "mail" } else { &name },
                "failure",
            );
            let status = error_status(&err);
            render_mail(
                &state,
                &session,
                Some(err.to_string()),
                None,
                Some(&form),
                status,
            )
        }
    }
}
