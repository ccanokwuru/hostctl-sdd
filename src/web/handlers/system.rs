//! System handlers: doctor checks, initialization, and full sync (SPEC-08).

use std::collections::HashMap;

use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Extension;

use crate::cli::system::{initialize_root_with_units_dir, run_doctor_checks};
use crate::core::errors::{HostctlError, Result};
use crate::security::session::Session;
use crate::web::handlers::{
    audit_ui, error_status, form_bool, layout, redirect_flash, render_status, try_lock, FlashQuery,
};
use crate::web::state::AppState;
use crate::web::sync::sync_root;
use crate::web::templates::{DoctorCheckRow, SystemTemplate};

async fn render_system(
    state: &AppState,
    session: &Session,
    error: Option<String>,
    flash: Option<String>,
    init_email: String,
    init_force: bool,
    status: StatusCode,
) -> Response {
    let root = state.root().to_path_buf();
    let checks = tokio::task::spawn_blocking(move || run_doctor_checks(&root))
        .await
        .unwrap_or_default();
    let all_passed = checks.iter().all(|c| c.passed);
    let check_rows: Vec<DoctorCheckRow> = checks
        .into_iter()
        .map(|c| DoctorCheckRow {
            name: c.name,
            passed: c.passed,
            details: c.details.unwrap_or_default(),
        })
        .collect();
    let initialized = state.root().join("@config/host.json").is_file();
    let acme_email = state
        .load_config()
        .map(|c| c.acme_email)
        .unwrap_or_default();
    let template = SystemTemplate {
        layout: layout(session, "system"),
        error,
        flash,
        checks: check_rows,
        all_passed,
        initialized,
        acme_email,
        init_email,
        init_force,
    };
    render_status(status, &template)
}

pub async fn system_get(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Query(query): Query<FlashQuery>,
) -> Response {
    render_system(
        &state,
        &session,
        None,
        query.flash,
        String::new(),
        false,
        StatusCode::OK,
    )
    .await
}

pub async fn system_sync_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
) -> Response {
    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "sync host") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_system(
                &state,
                &session,
                Some(err.to_string()),
                None,
                String::new(),
                false,
                status,
            )
            .await;
        }
    };
    let root = state.root().to_path_buf();
    let result = sync_root(&root, true).await;
    drop(lock);
    match result {
        Ok(summary) => {
            let mut message = format!(
                "Synced: {} network(s), {} database engine(s), {} static app(s), {} service(s), {} mail server(s)",
                summary.networks,
                summary.databases,
                summary.statics,
                summary.services,
                summary.mail_servers
            );
            if summary.caddy_reloaded {
                message.push_str("; routes validated and Caddy reloaded");
            }
            if let Some(caddy_error) = summary.caddy_error {
                audit_ui(state.root(), &session, "system.sync", "host", "failure");
                return render_system(
                    &state,
                    &session,
                    Some(format!(
                        "Registry and staging synced, but Caddy reload failed: {}",
                        caddy_error
                    )),
                    Some(message),
                    String::new(),
                    false,
                    StatusCode::BAD_GATEWAY,
                )
                .await;
            }
            audit_ui(state.root(), &session, "system.sync", "host", "ok");
            render_system(
                &state,
                &session,
                None,
                Some(message),
                String::new(),
                false,
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            audit_ui(state.root(), &session, "system.sync", "host", "failure");
            let status = error_status(&err);
            render_system(
                &state,
                &session,
                Some(err.to_string()),
                None,
                String::new(),
                false,
                status,
            )
            .await
        }
    }
}

pub async fn system_init_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let email = form
        .get("email")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let force = form_bool(&form, "force");
    let init_email = email.clone().unwrap_or_default();

    if force {
        let confirm = form.get("confirm").map(|s| s.trim()).unwrap_or("");
        if confirm != "init" {
            let err = HostctlError::confirmation_required(
                "Type 'init' to confirm forced re-initialization",
            );
            let status = error_status(&err);
            return render_system(
                &state,
                &session,
                Some(err.to_string()),
                None,
                init_email,
                force,
                status,
            )
            .await;
        }
    }

    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "initialize host") {
        Ok(lock) => lock,
        Err(err) => {
            let status = error_status(&err);
            return render_system(
                &state,
                &session,
                Some(err.to_string()),
                None,
                init_email,
                force,
                status,
            )
            .await;
        }
    };

    let root = state.root().to_path_buf();
    let units_dir = state.inner.systemd_user_dir_override.clone();
    let outcome: Result<_> = (|| {
        initialize_root_with_units_dir(&root, email, force, units_dir.as_deref())
    })();
    let result: Result<String> = match outcome {
        Ok(outcome) => match sync_root(state.root(), false).await {
            Ok(_) => Ok(format!(
                "Initialized hostctl (ACME email: {}); {} systemd unit(s) installed; registry synced",
                outcome.acme_email,
                outcome.ui_units.len()
            )),
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    drop(lock);

    match result {
        Ok(message) => {
            audit_ui(state.root(), &session, "system.init", "host", "ok");
            redirect_flash("/system", &message)
        }
        Err(err) => {
            audit_ui(state.root(), &session, "system.init", "host", "failure");
            let status = error_status(&err);
            render_system(
                &state,
                &session,
                Some(err.to_string()),
                None,
                init_email,
                force,
                status,
            )
            .await
        }
    }
}
