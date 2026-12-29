//! Argon2id admin authentication (`@config/auth/users.json`, SPEC-09.R1–R2).
//!
//! OWASP recommended parameters: `m = 19456 KiB`, `t = 2`, `p = 1`.
//! The users file is always written atomically with mode 0600.

use std::path::{Path, PathBuf};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_secret_dir, write_secret};

/// OWASP Argon2id memory cost (KiB).
pub const ARGON2_MEMORY_KIB: u32 = 19_456;
/// OWASP Argon2id iterations.
pub const ARGON2_TIME_COST: u32 = 2;
/// OWASP Argon2id parallelism.
pub const ARGON2_PARALLELISM: u32 = 1;
/// Minimum admin password length accepted by `hostctl ui password`.
pub const MIN_PASSWORD_LEN: usize = 8;
/// Maximum admin password length accepted.
pub const MAX_PASSWORD_LEN: usize = 512;

/// Path to `@config/auth/users.json`.
pub fn users_path(root: &Path) -> PathBuf {
    root.join("@config/auth/users.json")
}

/// Persisted admin user record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UserRecord {
    pub username: String,
    pub password_hash: String,
    #[serde(default)]
    pub updated_at: String,
}

/// Contents of `users.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsersFile {
    #[serde(default)]
    pub users: Vec<UserRecord>,
}

fn argon2() -> Result<Argon2<'static>> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_TIME_COST,
        ARGON2_PARALLELISM,
        None,
    )
    .map_err(|e| HostctlError::config_error(format!("Invalid Argon2 parameters: {}", e)))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Validate an admin username (`^[A-Za-z0-9._-]{1,64}$`).
pub fn validate_username(username: &str) -> Result<()> {
    let valid = !username.is_empty()
        && username.len() <= 64
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    if !valid {
        return Err(HostctlError::validation(format!(
            "Invalid username '{}' (allowed: A-Z a-z 0-9 . _ -, max 64 chars)",
            username
        )));
    }
    Ok(())
}

/// Validate a new password against basic length constraints.
pub fn validate_password(password: &str) -> Result<()> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(HostctlError::validation(format!(
            "Password must be at least {} characters",
            MIN_PASSWORD_LEN
        )));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(HostctlError::validation(format!(
            "Password must be at most {} characters",
            MAX_PASSWORD_LEN
        )));
    }
    Ok(())
}

/// Hash a password with Argon2id using the OWASP parameters.
pub fn hash_password(password: &str) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    getrandom::getrandom(&mut salt_bytes)
        .map_err(|e| HostctlError::io_error(format!("Failed to generate salt: {}", e)))?;
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|e| HostctlError::io_error(format!("Failed to encode salt: {}", e)))?;
    let hash = argon2()?
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| HostctlError::io_error(format!("Failed to hash password: {}", e)))?;
    Ok(hash.to_string())
}

/// Verify a password against a stored Argon2id PHC string.
pub fn verify_password(password_hash: &str, password: &str) -> bool {
    if !password_hash.starts_with("$argon2id$") {
        return false;
    }
    let parsed = match PasswordHash::new(password_hash) {
        Ok(parsed) => parsed,
        Err(_) => return false,
    };
    let Ok(argon) = argon2() else {
        return false;
    };
    argon.verify_password(password.as_bytes(), &parsed).is_ok()
}

/// Load `users.json`, returning an empty set when the file does not exist.
pub fn load_users(root: &Path) -> Result<UsersFile> {
    let path = users_path(root);
    if !path.exists() {
        return Ok(UsersFile::default());
    }
    let content = std::fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read users file {}: {}",
            path.display(),
            e
        ))
    })?;
    let parsed: UsersFile = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!("Invalid users.json {}: {}", path.display(), e))
    })?;
    Ok(parsed)
}

/// Write `users.json` atomically with mode 0600.
fn save_users(root: &Path, users: &UsersFile) -> Result<()> {
    let path = users_path(root);
    if let Some(parent) = path.parent() {
        ensure_secret_dir(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(users)
        .map_err(|e| HostctlError::json_error(e))?;
    bytes.push(b'\n');
    write_secret(&path, &bytes)
}

/// Return true when at least one admin user exists (SPEC-09.R2).
pub fn has_any_user(root: &Path) -> Result<bool> {
    Ok(!load_users(root)?.users.is_empty())
}

/// Set or rotate an admin password, storing only the Argon2id hash.
pub fn set_password(root: &Path, username: &str, password: &str) -> Result<()> {
    validate_username(username)?;
    validate_password(password)?;
    let hash = hash_password(password)?;
    let mut users = load_users(root)?;
    let now = Utc::now().to_rfc3339();
    if let Some(existing) = users.users.iter_mut().find(|u| u.username == username) {
        existing.password_hash = hash;
        existing.updated_at = now;
    } else {
        users.users.push(UserRecord {
            username: username.to_string(),
            password_hash: hash,
            updated_at: now,
        });
        users.users.sort_by(|a, b| a.username.cmp(&b.username));
    }
    save_users(root, &users)
}

/// Verify a username/password pair against `users.json`.
///
/// Runs a dummy Argon2id verification when the user does not exist so a
/// missing account is not trivially distinguishable by response timing.
pub fn verify_user(root: &Path, username: &str, password: &str) -> Result<bool> {
    let users = load_users(root)?;
    if let Some(user) = users.users.iter().find(|u| u.username == username) {
        return Ok(verify_password(&user.password_hash, password));
    }
    // Dummy verify to reduce username enumeration timing signal.
    if let Some(any) = users.users.first() {
        let _ = verify_password(&any.password_hash, password);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn hash_uses_argon2id_owasp_parameters() {
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password(&hash, "correct horse battery staple"));
        assert!(!verify_password(&hash, "wrong"));
    }

    #[test]
    fn set_password_persists_0600_and_verifies() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        assert!(!has_any_user(root).unwrap());
        set_password(root, "admin", "super-secret-1").unwrap();
        assert!(has_any_user(root).unwrap());
        assert!(verify_user(root, "admin", "super-secret-1").unwrap());
        assert!(!verify_user(root, "admin", "bad-password").unwrap());
        assert!(!verify_user(root, "other", "super-secret-1").unwrap());
        let users = load_users(root).unwrap();
        assert_eq!(users.users.len(), 1);
        assert!(users.users[0].password_hash.starts_with("$argon2id$"));
        assert!(!std::fs::read_to_string(users_path(root))
            .unwrap()
            .contains("super-secret-1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(users_path(root))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rejects_short_password_and_bad_username() {
        let temp = TempDir::new().unwrap();
        assert!(set_password(temp.path(), "admin", "short").is_err());
        assert!(set_password(temp.path(), "../root", "long-enough-pass").is_err());
    }
}
