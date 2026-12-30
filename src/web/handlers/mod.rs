//! Axum route handlers for the SSR Web UI, JSON API and SSE logs.

pub mod api;
pub mod auth;
pub mod console;
pub mod databases;
pub mod extensions;
pub mod mail;
pub mod pages;
pub mod system;

use std::collections::HashMap;

use askama::Template;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::core::errors::{HostctlError, Result};
use crate::core::lock::{acquire_lock, LockGuard, LockType};
use crate::security::audit::audit;
use crate::security::session::Session;
use crate::security::validate_csrf;
use crate::web::assets::asset_urls;
use crate::web::middleware::secure_cookie;
use crate::web::state::AppState;
use crate::web::templates::Layout;

/// Build the shared layout view-model for authenticated pages.
pub fn layout(session: &Session, active: &'static str) -> Layout {
    Layout {
        assets: asset_urls(),
        csrf: session.csrf.clone(),
        username: session.username.clone(),
        active,
        no_users: false,
    }
}

/// Render an Askama template into an HTML response.
pub fn render<T: Template>(template: &T) -> Response {
    render_status(StatusCode::OK, template)
}

/// Render an Askama template with an explicit HTTP status.
pub fn render_status<T: Template>(status: StatusCode, template: &T) -> Response {
    match template.render() {
        Ok(body) => (status, Html(body)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Template rendering error: {}", err),
        )
            .into_response(),
    }
}

/// 303 redirect helper.
pub fn redirect(location: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, location.to_string())],
    )
        .into_response()
}

/// Redirect with a flash message query parameter.
pub fn redirect_flash(location: &str, msg: &str) -> Response {
    let encoded: String = url::form_urlencoded::byte_serialize(msg.as_bytes()).collect();
    let sep = if location.contains('?') { '&' } else { '?' };
    redirect(&format!("{}{}flash={}", location, sep, encoded))
}

/// Minimal HTML escaping for plain error pages.
pub fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Plain HTML error response (always escapes the message).
pub fn error_page(status: StatusCode, message: &str) -> Response {
    let body = format!(
        "<!doctype html><html><body><h1>Error</h1><p>{}</p></body></html>",
        html_escape(message)
    );
    (status, Html(body)).into_response()
}

/// Map internal errors to appropriate HTTP status codes.
pub fn error_status(err: &HostctlError) -> StatusCode {
    match err {
        HostctlError::ValidationError(_)
        | HostctlError::PathTraversal(_)
        | HostctlError::ConfigError(_)
        | HostctlError::SchemaValidationError(_)
        | HostctlError::InvalidArgument(_)
        | HostctlError::ConfirmationRequired(_) => StatusCode::BAD_REQUEST,
        HostctlError::NotFound(_) => StatusCode::NOT_FOUND,
        HostctlError::AlreadyExists(_) | HostctlError::DependencyConflict(_) => StatusCode::CONFLICT,
        HostctlError::LockContention(_) => StatusCode::CONFLICT,
        HostctlError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
        HostctlError::CaddyReloadFailed(_) => StatusCode::BAD_GATEWAY,
        HostctlError::DeployRolledBack(_) => StatusCode::INTERNAL_SERVER_ERROR,
        HostctlError::RollbackFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// Small HTML fragment used by HTMX targets.
pub fn fragment(status: StatusCode, class: &str, message: &str) -> Response {
    let body = format!(
        "<div class=\"{}\">{}</div>",
        class,
        html_escape(message)
    );
    (status, Html(body)).into_response()
}

/// Acquire an exclusive mutation lock immediately (non-blocking).
pub fn try_lock(state: &AppState, action: &str) -> Result<LockGuard> {
    acquire_lock(state.root(), LockType::Exclusive, 0).map_err(|err| match err {
        HostctlError::LockContention(_) => {
            HostctlError::lock_contention(format!("Host is busy; could not {}", action))
        }
        other => other,
    })
}

/// Record an audit entry for a Web UI session action (best effort).
pub fn audit_ui(root: &std::path::Path, session: &Session, action: &str, target: &str, outcome: &str) {
    let actor = format!("ui:{}", session.username);
    let _ = audit(root, &actor, action, target, outcome);
}

/// Record an audit entry for a deploy token or CLI actor (best effort).
pub fn audit_actor(root: &std::path::Path, actor: &str, action: &str, target: &str, outcome: &str) {
    let _ = audit(root, actor, action, target, outcome);
}

/// True when the request should receive the `Secure` cookie attribute.
pub fn secure_cookie_for(state: &AppState, headers: &HeaderMap) -> bool {
    let public = state
        .load_config()
        .map(|c| c.ui.public_exposure.enabled)
        .unwrap_or(false);
    secure_cookie(headers, public)
}

/// Validate CSRF from either the header or a parsed form/multipart token.
pub fn csrf_valid(session: &Session, headers: &HeaderMap, form_token: Option<&str>) -> bool {
    if let Some(provided) = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) {
        if validate_csrf(&session.csrf, Some(provided)) {
            return true;
        }
    }
    validate_csrf(&session.csrf, form_token)
}

/// Optional flash query string.
#[derive(Debug, Default, Deserialize)]
pub struct FlashQuery {
    pub flash: Option<String>,
}

/// Extract a checkbox/boolean form value.
pub fn form_bool(form: &HashMap<String, String>, key: &str) -> bool {
    form.get(key)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes"))
        .unwrap_or(false)
}

/// Split a comma-separated field into trimmed non-empty values.
pub fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// True if a string looks like a valid local redirect target.
pub fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(value)
            if value.starts_with('/')
                && !value.starts_with("//")
                && !value.contains('\\')
                && !value.contains('\n')
                && !value.contains('\r') =>
        {
            value.to_string()
        }
        _ => "/".to_string(),
    }
}
