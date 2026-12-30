//! Extension handlers: list and apply templates (SPEC-13, SPEC-08).

use std::collections::HashMap;

use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Extension;

use crate::core::errors::Result;
use crate::extensions::{apply_extension, list_extensions};
use crate::security::session::Session;
use crate::web::handlers::{
    audit_ui, error_status, form_bool, layout, redirect_flash, render_status, try_lock, FlashQuery,
};
use crate::web::state::AppState;
use crate::web::sync::sync_root;
use crate::web::templates::{ExtensionRow, ExtensionsTemplate};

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
) -> ExtensionsTemplate {
    let (extensions, list_error) = match list_extensions(state.root()) {
        Ok(list) => (list, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let rows: Vec<ExtensionRow> = extensions
        .into_iter()
        .map(|ext| ExtensionRow {
            name: ext.name,
            version: ext.version,
            enabled: ext.enabled,
            kind: ext.kind.as_str().to_string(),
            description: ext.description,
            image: ext.service.image,
            internal_port: ext.service.internal_port,
            protocol: ext.service.protocol,
            networks: ext.service.networks.join(", "),
        })
        .collect();
    let field = |key: &str| -> String {
        form.and_then(|f| f.get(key))
            .cloned()
            .unwrap_or_default()
    };
    let dry_run = form
        .map(|f| form_bool(f, "dry_run"))
        .unwrap_or(false);
    ExtensionsTemplate {
        layout: layout(session, "extensions"),
        error: error.or(list_error),
        flash,
        extensions: rows,
        form_extension: field("extension"),
        form_name: field("name"),
        form_domains: field("domains"),
        form_image: field("image"),
        form_dry_run: dry_run,
    }
}

fn render_extensions(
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

pub async fn extensions_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_extensions(&state, &session, None, query.flash, None, StatusCode::OK)
}

pub async fn extensions_apply_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let extension = form
        .get("extension")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let name = form
        .get("name")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let domains = split_list(form.get("domains").map(|s| s.as_str()).unwrap_or(""));
    let image = form
        .get("image")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let dry_run = form_bool(&form, "dry_run");

    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "apply extension") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_extensions(
                &state,
                &session,
                Some(err.to_string()),
                None,
                Some(&form),
                status,
            );
        }
    };

    let apply_result: Result<_> = (|| {
        apply_extension(
            state.root(),
            &extension,
            &name,
            domains,
            image.as_deref(),
            dry_run,
        )
    })();
    let result: Result<_> = match apply_result {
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
                    "DRY RUN: would create web service '{}' from extension '{}' ({}) with image {} and internal port {}",
                    res.name, res.extension, res.version, res.image, res.internal_port
                )
            } else {
                format!(
                    "Created web service '{}' from extension '{}' ({}) at {}; registry synced",
                    res.name, res.extension, res.version, res.manifest_path
                )
            };
            audit_ui(
                state.root(),
                &session,
                "ext.apply",
                &res.name,
                if res.dry_run { "dry-run" } else { "ok" },
            );
            redirect_flash("/extensions", &message)
        }
        Err(err) => {
            audit_ui(
                state.root(),
                &session,
                "ext.apply",
                if name.is_empty() { &extension } else { &name },
                "failure",
            );
            let status = error_status(&err);
            render_extensions(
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
