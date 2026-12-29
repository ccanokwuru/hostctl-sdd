//! Login / logout handlers (SPEC-08, SPEC-09.R1–R4).

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Form, Query, State};
use axum::http::header::{self, HeaderMap, HeaderValue, SET_COOKIE};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use crate::security::auth::{has_any_user, verify_user};
use crate::security::session::{
    build_logout_cookie, build_session_cookie, create_session, extract_session_cookie, sign_session,
    verify_session, Session,
};
use crate::web::assets::asset_urls;
use crate::web::handlers::{
    audit_ui, redirect, render, render_status, safe_next, secure_cookie_for,
};
use crate::web::middleware::client_ip;
use crate::web::state::AppState;
use crate::web::templates::LoginTemplate;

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
