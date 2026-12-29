//! HMAC-SHA256 session cookies and `session.key` management (SPEC-09.R3).
//!
//! Sessions are stateless signed tokens containing the username, issue/expiry
//! timestamps, and the per-session CSRF token. The HMAC key is a 32-byte
//! random secret persisted at `@config/auth/session.key` with mode 0600.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_secret_dir, write_secret};

/// Session cookie name.
pub const SESSION_COOKIE: &str = "hostctl_session";

type HmacSha256 = Hmac<Sha256>;

/// Signed session payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub username: String,
    pub issued_at: u64,
    pub expires_at: u64,
    pub csrf: String,
}

/// Path to `@config/auth/session.key`.
pub fn session_key_path(root: &Path) -> PathBuf {
    root.join("@config/auth/session.key")
}

/// Current Unix time in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Load the persisted HMAC key, generating it with OsRng on first use.
///
/// The file is written atomically with mode 0600 (SPEC-09.R3, SPEC-09.R12).
pub fn load_or_create_session_key(root: &Path) -> Result<[u8; 32]> {
    let path = session_key_path(root);
    if path.exists() {
        let bytes = std::fs::read(&path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read session key {}: {}",
                path.display(),
                e
            ))
        })?;
        if bytes.len() < 32 {
            return Err(HostctlError::validation(format!(
                "Session key {} is invalid (expected 32 bytes, found {})",
                path.display(),
                bytes.len()
            )));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes[..32]);
        return Ok(key);
    }

    if let Some(parent) = path.parent() {
        ensure_secret_dir(parent)?;
    }
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key)
        .map_err(|e| HostctlError::io_error(format!("Failed to generate session key: {}", e)))?;
    write_secret(&path, &key)?;
    Ok(key)
}

/// Generate a random CSRF token (32 bytes, base64url without padding).
pub fn generate_csrf_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::getrandom(&mut bytes).is_err() {
        // Extremely unlikely; fall back to a time/counter-based value.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes[..16].copy_from_slice(&now.to_le_bytes());
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Create a signed session token for `username` valid for `ttl_secs`.
pub fn create_session(
    _key: &[u8; 32],
    username: &str,
    ttl_secs: u32,
) -> Result<Session> {
    let issued_at = now_unix();
    let session = Session {
        username: username.to_string(),
        issued_at,
        expires_at: issued_at.saturating_add(ttl_secs as u64),
        csrf: generate_csrf_token(),
    };
    Ok(session)
}

/// Sign a session payload: `base64url(json).base64url(hmac_sha256)`.
pub fn sign_session(key: &[u8; 32], session: &Session) -> Result<String> {
    let payload = serde_json::to_vec(session).map_err(HostctlError::json_error)?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload);
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| HostctlError::config_error(format!("Invalid HMAC key: {}", e)))?;
    mac.update(payload_b64.as_bytes());
    let sig = mac.finalize().into_bytes();
    Ok(format!(
        "{}.{}",
        payload_b64,
        URL_SAFE_NO_PAD.encode(sig)
    ))
}

/// Verify a signed cookie token at `now` seconds, rejecting tampering/expiry.
pub fn verify_session_at(key: &[u8; 32], token: &str, now: u64) -> Option<Session> {
    let (payload_b64, sig_b64) = token.split_once('.')?;
    let sig_bytes = URL_SAFE_NO_PAD.decode(sig_b64).ok()?;
    let mut mac = HmacSha256::new_from_slice(key).ok()?;
    mac.update(payload_b64.as_bytes());
    mac.verify_slice(&sig_bytes).ok()?;

    let payload = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let session: Session = serde_json::from_slice(&payload).ok()?;
    if session.expires_at <= now || session.username.is_empty() || session.csrf.is_empty() {
        return None;
    }
    Some(session)
}

/// Verify a signed cookie token using the current clock.
pub fn verify_session(key: &[u8; 32], token: &str) -> Option<Session> {
    verify_session_at(key, token, now_unix())
}

/// Build the `Set-Cookie` header value for a session.
///
/// `HttpOnly; SameSite=Lax; Path=/` always; `Secure` when `secure` is true
/// (HTTPS via `X-Forwarded-Proto` or `publicExposure.enabled == true`).
pub fn build_session_cookie(token: &str, ttl_secs: u32, secure: bool) -> String {
    let mut value = format!(
        "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
        SESSION_COOKIE, token, ttl_secs
    );
    if secure {
        value.push_str("; Secure");
    }
    value
}

/// Build the `Set-Cookie` header value that clears the session cookie.
pub fn build_logout_cookie(secure: bool) -> String {
    let mut value = format!(
        "{}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0",
        SESSION_COOKIE
    );
    if secure {
        value.push_str("; Secure");
    }
    value
}

/// Extract a cookie value by name from a `Cookie` header.
pub fn extract_cookie_from_str(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=') {
            if key.trim() == name {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// Extract a cookie value by name from HTTP headers.
pub fn extract_cookie(headers: &http::HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(http::header::COOKIE).iter() {
        let Ok(header) = value.to_str() else {
            continue;
        };
        if let Some(found) = extract_cookie_from_str(header, name) {
            return Some(found);
        }
    }
    None
}

/// Convenience helper for the session cookie.
pub fn extract_session_cookie(headers: &http::HeaderMap) -> Option<String> {
    extract_cookie(headers, SESSION_COOKIE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn session_key_created_0600_and_reused() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let key1 = load_or_create_session_key(root).unwrap();
        let key2 = load_or_create_session_key(root).unwrap();
        assert_eq!(key1, key2);
        assert_ne!(key1, [0u8; 32]);
        assert_eq!(std::fs::metadata(session_key_path(root)).unwrap().len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(session_key_path(root))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn sign_and_verify_round_trip_and_tamper_rejection() {
        let key = [7u8; 32];
        let session = create_session(&key, "admin", 3600).unwrap();
        let token = sign_session(&key, &session).unwrap();
        let verified = verify_session(&key, &token).unwrap();
        assert_eq!(verified, session);

        let tampered = format!("{}x", token);
        assert!(verify_session(&key, &tampered).is_none());

        let mut expired = session.clone();
        expired.expires_at = 1;
        let expired_token = sign_session(&key, &expired).unwrap();
        assert!(verify_session_at(&key, &expired_token, 2).is_none());
    }

    #[test]
    fn cookie_attributes() {
        let plain = build_session_cookie("abc", 43200, false);
        assert!(plain.contains("HttpOnly"));
        assert!(plain.contains("SameSite=Lax"));
        assert!(plain.contains("Path=/"));
        assert!(plain.contains("Max-Age=43200"));
        assert!(!plain.contains("Secure"));
        let secure = build_session_cookie("abc", 43200, true);
        assert!(secure.contains("; Secure"));
        let logout = build_logout_cookie(false);
        assert!(logout.contains("Max-Age=0"));
    }
}
