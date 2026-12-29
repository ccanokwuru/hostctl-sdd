//! Security primitives for the Web UI and HTTP API (SPEC-09).
//!
//! - Argon2id admin passwords (`@config/auth/users.json`, 0600)
//! - HMAC-SHA256 session cookies (`@config/auth/session.key`, 0600)
//! - CSRF validation and strict Content Security Policy helpers
//! - Scoped CI/CD deploy tokens (`@config/auth/tokens.json`, 0600)
//! - In-memory per-IP login brute-force protection
//! - JSONL audit logging (never logs secret values or tokens)

pub mod audit;
pub mod auth;
pub mod rate_limit;
pub mod session;
pub mod tokens;

pub use audit::audit;
pub use auth::{
    hash_password, has_any_user, set_password, users_path, verify_password, verify_user,
};
pub use rate_limit::LoginRateLimiter;
pub use session::{
    build_logout_cookie, build_session_cookie, extract_session_cookie, generate_csrf_token,
    load_or_create_session_key, session_key_path, sign_session, verify_session, Session,
    SESSION_COOKIE,
};
pub use tokens::{
    create_token, list_tokens, record_token_use, revoke_token, scopes_for_apps, tokens_path,
    verify_token, TokenRecord,
};

/// Strict Content Security Policy for HTML responses.
///
/// Alpine's CSP build is embedded so `script-src 'self'` works without
/// `'unsafe-eval'` (SPEC-09.R7, ADR-003).
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'";

/// All security headers required on HTML responses (SPEC-09.R7).
pub const SECURITY_HEADERS: [(&str, &str); 3] = [
    ("Content-Security-Policy", CONTENT_SECURITY_POLICY),
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "DENY"),
];

/// Constant-time byte comparison for CSRF tokens and signatures.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    if a.len() != b.len() {
        return false;
    }
    a.ct_eq(b).into()
}

/// Validate a CSRF token supplied via header, query, or form field.
pub fn validate_csrf(expected: &str, provided: Option<&str>) -> bool {
    match provided {
        Some(value) if !value.is_empty() => constant_time_eq(expected.as_bytes(), value.as_bytes()),
        _ => false,
    }
}
