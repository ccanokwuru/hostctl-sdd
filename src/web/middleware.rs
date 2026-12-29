//! Axum middleware: activity tracking, session auth, CSRF, security headers.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::security::session::{extract_session_cookie, verify_session, Session};
use crate::security::{validate_csrf, SECURITY_HEADERS};

use super::state::AppState;

/// Track request activity for the idle watchdog.
pub async fn activity_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    state.touch();
    next.run(request).await
}

/// Add strict security headers (CSP, nosniff, frame deny) to responses.
pub async fn security_headers_middleware(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in SECURITY_HEADERS {
        let header_name = HeaderName::from_static(name.to_ascii_lowercase().leak());
        if !response.headers().contains_key(&header_name) {
            if let Ok(header_value) = HeaderValue::from_str(value) {
                response.headers_mut().insert(header_name, header_value);
            }
        }
    }
    response
}

/// Require an authenticated session cookie.
///
/// GET/HEAD requests for HTML redirect to `/login`; API paths and other
/// requests return `401 Unauthorized` JSON.
pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    state.touch();
    let token = extract_session_cookie(request.headers());
    let session = token
        .as_deref()
        .and_then(|t| verify_session(&state.inner.session_key, t));

    let Some(session) = session else {
        return unauthenticated_response(&request);
    };

    request.extensions_mut().insert(session);
    next.run(request).await
}

fn unauthenticated_response(request: &Request) -> Response {
    let path = request.uri().path();
    let method = request.method();
    let accept = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let is_api = path.starts_with("/api/");
    let wants_html = accept.contains("text/html");
    let is_get = matches!(*method, Method::GET | Method::HEAD);

    if !is_api && is_get && !accept.contains("application/json") {
        // Browser navigation / HTMX partial: redirect to the login page.
        let location = if path == "/" {
            "/login".to_string()
        } else {
            format!("/login?next={}", path)
        };
        return (
            StatusCode::SEE_OTHER,
            [(header::LOCATION, location)],
        )
            .into_response();
    }
    let _ = wants_html;
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": "unauthorized" })),
    )
        .into_response()
}

/// Validate CSRF for state-changing session-authenticated requests (SPEC-09.R5).
///
/// Checks `X-CSRF-Token`, then `_csrf` in `application/x-www-form-urlencoded`
/// bodies (body is buffered and restored). `multipart/form-data` requests are
/// validated by their handlers against the `_csrf` form field because the
/// upload body can be large and must not be buffered in middleware.
pub async fn csrf_middleware(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }
    let Some(session) = request.extensions().get::<Session>().cloned() else {
        return next.run(request).await;
    };

    // 1. Header token.
    if let Some(provided) = request
        .headers()
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
    {
        if validate_csrf(&session.csrf, Some(provided)) {
            return next.run(request).await;
        }
        return csrf_rejected(&request);
    }

    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if content_type.starts_with("application/x-www-form-urlencoded") {
        let (parts, body) = request.into_parts();
        let bytes = match axum::body::to_bytes(body, 512 * 1024).await {
            Ok(bytes) => bytes,
            Err(_) => return csrf_rejected_parts(&parts),
        };
        let mut provided: Option<String> = None;
        for (k, v) in url::form_urlencoded::parse(&bytes) {
            if k == "_csrf" {
                provided = Some(v.into_owned());
                break;
            }
        }
        if !validate_csrf(&session.csrf, provided.as_deref()) {
            return csrf_rejected_parts(&parts);
        }
        let rebuilt = Request::from_parts(parts, Body::from(bytes));
        return next.run(rebuilt).await;
    }

    if content_type.starts_with("multipart/form-data") {
        // Handler validates `_csrf` multipart field (see handlers).
        return next.run(request).await;
    }

    csrf_rejected(&request)
}

fn csrf_rejected(request: &Request) -> Response {
    if request.uri().path().starts_with("/api/") {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "csrf validation failed" })),
        )
            .into_response();
    }
    (StatusCode::FORBIDDEN, "CSRF validation failed").into_response()
}

fn csrf_rejected_parts(request: &axum::http::request::Parts) -> Response {
    if request.uri.path().starts_with("/api/") {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "csrf validation failed" })),
        )
            .into_response();
    }
    (StatusCode::FORBIDDEN, "CSRF validation failed").into_response()
}

/// Extract client IP for login rate limiting.
///
/// Prefers `X-Forwarded-For` (Caddy sets it for public exposure), then
/// `X-Real-IP`, then the socket peer address.
pub fn client_ip(headers: &HeaderMap, connect_info: Option<&ConnectInfo<SocketAddr>>) -> IpAddr {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next() {
            if let Ok(ip) = first.trim().parse::<IpAddr>() {
                return ip;
            }
        }
    }
    if let Some(real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        if let Ok(ip) = real.trim().parse::<IpAddr>() {
            return ip;
        }
    }
    connect_info
        .map(|info| info.0.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
}

/// True when the cookie should carry the `Secure` attribute (SPEC-09.R3).
pub fn secure_cookie(headers: &HeaderMap, public_exposure_enabled: bool) -> bool {
    if public_exposure_enabled {
        return true;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|proto| {
            proto
                .split(',')
                .next()
                .map(|p| p.trim().eq_ignore_ascii_case("https"))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}
