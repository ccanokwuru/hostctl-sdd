//! Login / logout and first-run setup handlers (SPEC-08, SPEC-09.R1–R4).

use std::net::SocketAddr;
use std::path::Path;

use axum::extract::{ConnectInfo, Form, Query, State};
use axum::http::header::{self, HeaderMap, HeaderValue, SET_COOKIE};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use crate::core::errors::Result;
use crate::security::auth::{has_any_user, set_password, verify_user};
use crate::security::session::{
    build_logout_cookie, build_session_cookie, create_session, extract_cookie,
    extract_session_cookie, generate_csrf_token, sign_session, verify_session, Session,
};
use crate::security::validate_csrf;
use crate::web::assets::asset_urls;
use crate::web::handlers::{
    audit_ui, redirect, render, render_status, safe_next, secure_cookie_for, try_lock,
};
use crate::web::middleware::client_ip;
use crate::web::state::AppState;
use crate::web::templates::{LoginTemplate, SetupTemplate};

const SETUP_CSRF_COOKIE: &str = "hostctl_setup_csrf";

fn build_setup_csrf_cookie(token: &str, secure: bool) -> String {
    let mut value = format!(
        "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=600",
        SETUP_CSRF_COOKIE, token
    );
    if secure {
        value.push_str("; Secure");
    }
    value
}

/// Optional first-run admin bootstrap from environment variables.
///
/// Only runs when no admin user exists and `HOSTCTL_ADMIN_PASSWORD` is set.
/// `HOSTCTL_ADMIN_USER` defaults to `admin`. Never logs the password.
pub fn bootstrap_admin_from_env(root: &Path) -> Result<Option<String>> {
    if has_any_user(root)? {
        return Ok(None);
    }
    let password = std::env::var("HOSTCTL_ADMIN_PASSWORD").unwrap_or_default();
    if password.is_empty() {
        return Ok(None);
    }
    let username = std::env::var("HOSTCTL_ADMIN_USER")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "admin".to_string());
    let _guard = crate::core::lock::acquire_exclusive_lock(root, 0)?;
    if has_any_user(root)? {
        return Ok(None);
    }
    set_password(root, &username, &password)?;
    let _ = crate::security::audit::audit(
        root,
        "ui:bootstrap",
        "auth.bootstrap",
        &username,
        "ok",
    );
    Ok(Some(username))
}

#[derive(Debug, Default, Deserialize)]
pub struct LoginQuery {
    pub next: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LoginForm {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub next: Option<String>,
}

fn login_page(
    error: Option<String>,
    no_users: bool,
    username: String,
    next: String,
) -> Response {
    let template = LoginTemplate {
        assets: asset_urls(),
        error,
        no_users,
        username,
        next,
    };
    render(&template)
}

pub async fn login_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LoginQuery>,
) -> Response {
    let next = safe_next(query.next.as_deref());
    if let Some(token) = extract_session_cookie(&headers) {
        if verify_session(&state.inner.session_key, &token).is_some() {
            return redirect(&next);
        }
    }
    let no_users = has_any_user(state.root()).unwrap_or(false) == false;
    login_page(None, no_users, String::new(), next)
}

pub async fn login_post(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let ip = client_ip(&headers, Some(&ConnectInfo(peer)));
    let next = safe_next(form.next.as_deref());
    let no_users = has_any_user(state.root()).unwrap_or(false) == false;

    if let Some(retry_after) = state.inner.rate_limiter.check(ip) {
        let template = LoginTemplate {
            assets: asset_urls(),
            error: Some(format!(
                "Too many failed login attempts. Try again in {} seconds.",
                retry_after
            )),
            no_users,
            username: form.username.clone(),
            next,
        };
        let mut response = render_status(StatusCode::TOO_MANY_REQUESTS, &template);
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }

    let root = state.root().to_path_buf();
    let username = form.username.clone();
    let password = form.password.clone();
    let verified = tokio::task::spawn_blocking(move || verify_user(&root, &username, &password))
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(false);

    if !verified {
        state.inner.rate_limiter.record_failure(ip);
        let _ = crate::security::audit::audit(
            state.root(),
            &format!("ui:{}", form.username),
            "auth.login",
            &form.username,
            "failure",
        );
        return render_status(
            StatusCode::UNAUTHORIZED,
            &LoginTemplate {
                assets: asset_urls(),
                error: Some("Invalid username or password.".to_string()),
                no_users,
                username: form.username,
                next,
            },
        );
    }

    state.inner.rate_limiter.record_success(ip);
    state.touch();

    let config = state.load_config().unwrap_or_default();
    let session = match create_session(
        &state.inner.session_key,
        &form.username,
        config.ui.session_ttl_secs,
    ) {
        Ok(session) => session,
        Err(err) => {
            return render_status(
                StatusCode::INTERNAL_SERVER_ERROR,
                &LoginTemplate {
                    assets: asset_urls(),
                    error: Some(err.to_string()),
                    no_users,
                    username: form.username,
                    next,
                },
            );
        }
    };
    let token = match sign_session(&state.inner.session_key, &session) {
        Ok(token) => token,
        Err(err) => {
            return render_status(
                StatusCode::INTERNAL_SERVER_ERROR,
                &LoginTemplate {
                    assets: asset_urls(),
                    error: Some(err.to_string()),
                    no_users,
                    username: form.username,
                    next,
                },
            );
        }
    };

    let secure = secure_cookie_for(&state, &headers);
    let cookie = build_session_cookie(&token, config.ui.session_ttl_secs, secure);
    let _ = crate::security::audit::audit(
        state.root(),
        &format!("ui:{}", form.username),
        "auth.login",
        &form.username,
        "ok",
    );

    let mut response = redirect(&next);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    response
}

fn setup_page(error: Option<String>, username: String) -> (SetupTemplate, String) {
    let csrf = generate_csrf_token();
    let template = SetupTemplate {
        assets: asset_urls(),
        error,
        username,
        csrf: csrf.clone(),
    };
    (template, csrf)
}

fn attach_cookie(mut response: Response, cookie: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().append(SET_COOKIE, value);
    }
    response
}

pub async fn setup_get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if has_any_user(state.root()).unwrap_or(false) {
        return redirect("/login");
    }
    let (template, csrf) = setup_page(None, "admin".to_string());
    let secure = secure_cookie_for(&state, &headers);
    let response = render(&template);
    attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure))
}

#[derive(Debug, Deserialize)]
pub struct SetupForm {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub confirm: String,
    #[serde(default, rename = "_csrf")]
    pub csrf: Option<String>,
}

pub async fn setup_post(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<SetupForm>,
) -> Response {
    let ip = client_ip(&headers, Some(&ConnectInfo(peer)));
    let secure = secure_cookie_for(&state, &headers);

    if has_any_user(state.root()).unwrap_or(false) {
        return redirect("/login");
    }

    let cookie_csrf = extract_cookie(&headers, SETUP_CSRF_COOKIE);
    if !validate_csrf(cookie_csrf.as_deref().unwrap_or(""), form.csrf.as_deref()) {
        let (template, csrf) = setup_page(
            Some("Security token expired; please try again.".to_string()),
            form.username,
        );
        let response = render_status(StatusCode::FORBIDDEN, &template);
        return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
    }

    if let Some(retry_after) = state.inner.rate_limiter.check(ip) {
        let (template, csrf) = setup_page(
            Some(format!(
                "Too many failed attempts. Try again in {} seconds.",
                retry_after
            )),
            form.username,
        );
        let mut response = render_status(StatusCode::TOO_MANY_REQUESTS, &template);
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
    }

    if form.password != form.confirm {
        state.inner.rate_limiter.record_failure(ip);
        let (template, csrf) =
            setup_page(Some("Passwords do not match.".to_string()), form.username);
        let response = render_status(StatusCode::BAD_REQUEST, &template);
        return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
    }

    let _guard = state.begin_mutation();
    let lock = match try_lock(&state, "create first admin") {
        Ok(lock) => lock,
        Err(err) => {
            let (template, csrf) = setup_page(Some(err.to_string()), form.username);
            let response = render_status(crate::web::handlers::error_status(&err), &template);
            return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
        }
    };
    if has_any_user(state.root()).unwrap_or(false) {
        drop(lock);
        return redirect("/login");
    }

    let root = state.root().to_path_buf();
    let username = form.username.trim().to_string();
    let password = form.password.clone();
    let set_result = tokio::task::spawn_blocking(move || set_password(&root, &username, &password))
        .await
        .unwrap_or_else(|e| Err(crate::core::errors::HostctlError::io_error(format!(
            "Setup task failed: {}",
            e
        ))));
    drop(lock);

    if let Err(err) = set_result {
        state.inner.rate_limiter.record_failure(ip);
        let _ = crate::security::audit::audit(
            state.root(),
            "ui:setup",
            "auth.setup",
            &form.username,
            "failure",
        );
        let (template, csrf) = setup_page(Some(err.to_string()), form.username);
        let response = render_status(StatusCode::BAD_REQUEST, &template);
        return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
    }

    state.inner.rate_limiter.record_success(ip);
    state.touch();
    let username = form.username.trim();
    let config = state.load_config().unwrap_or_default();
    let session = match create_session(&state.inner.session_key, username, config.ui.session_ttl_secs)
    {
        Ok(session) => session,
        Err(err) => {
            let (template, csrf) = setup_page(Some(err.to_string()), form.username);
            let response = render_status(StatusCode::INTERNAL_SERVER_ERROR, &template);
            return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
        }
    };
    let token = match sign_session(&state.inner.session_key, &session) {
        Ok(token) => token,
        Err(err) => {
            let (template, csrf) = setup_page(Some(err.to_string()), form.username);
            let response = render_status(StatusCode::INTERNAL_SERVER_ERROR, &template);
            return attach_cookie(response, &build_setup_csrf_cookie(&csrf, secure));
        }
    };
    let _ = crate::security::audit::audit(
        state.root(),
        &format!("ui:{}", username),
        "auth.setup",
        username,
        "ok",
    );
    let cookie = build_session_cookie(&token, config.ui.session_ttl_secs, secure);
    let response = redirect("/");
    attach_cookie(response, &cookie)
}

pub async fn logout_post(
    State(state): State<AppState>,
    Extension(session): Extension<Session>,
    headers: HeaderMap,
) -> Response {
    let secure = secure_cookie_for(&state, &headers);
    let cookie = build_logout_cookie(secure);
    audit_ui(state.root(), &session, "auth.logout", &session.username, "ok");
    let mut response = redirect("/login");
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    response.into_response()
}
