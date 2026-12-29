//! Scoped CI/CD deploy tokens (`@config/auth/tokens.json`, SPEC-09.R8–R10).
//!
//! Token format: `hctl_<24_char_id>_<32_byte_random_base64url>`.
//! Only the id, label, scopes, sha256(token), createdAt, and lastUsedAt are
//! persisted; the plaintext token is printed exactly once at creation.

use std::path::{Path, PathBuf};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_secret_dir, write_secret};
use crate::core::lock::acquire_exclusive_lock;
use crate::manifest::validate_name;

use super::constant_time_eq;

const TOKEN_ID_LEN: usize = 24;
const TOKEN_SECRET_BYTES: usize = 32;
const ID_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// Path to `@config/auth/tokens.json`.
pub fn tokens_path(root: &Path) -> PathBuf {
    root.join("@config/auth/tokens.json")
}

/// Persisted deploy token metadata (never contains the plaintext token).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenRecord {
    pub id: String,
    pub label: String,
    pub scopes: Vec<String>,
    /// Lowercase hex SHA-256 of the full plaintext token.
    pub sha256: String,
    pub created_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

impl TokenRecord {
    /// True for wildcard admin tokens (`["*"]`).
    pub fn is_wildcard(&self) -> bool {
        self.scopes.iter().any(|s| s == "*")
    }

    /// Whether this token is permitted to trigger deploys for `app`.
    ///
    /// - `["*"]` allows everything.
    /// - Otherwise the token must carry the `"api"` scope; a token scoped to
    ///   `["app"]` alone is rejected with 403 (SPEC-09.R10).
    /// - If any `app:<name>` entries are present, the target app must match.
    pub fn allows_deploy(&self, app: &str) -> bool {
        if self.is_wildcard() {
            return true;
        }
        if !self.scopes.iter().any(|s| s == "api") {
            return false;
        }
        let app_scopes: Vec<&str> = self
            .scopes
            .iter()
            .filter_map(|s| s.strip_prefix("app:"))
            .collect();
        if app_scopes.is_empty() {
            return true;
        }
        app_scopes.iter().any(|name| *name == app)
    }

    /// Wildcard tokens are admin tokens for `/api/v1/status`.
    pub fn is_admin(&self) -> bool {
        self.is_wildcard()
    }
}

/// Contents of `tokens.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokensFile {
    #[serde(default)]
    pub tokens: Vec<TokenRecord>,
}

fn load_tokens(root: &Path) -> Result<TokensFile> {
    let path = tokens_path(root);
    if !path.exists() {
        return Ok(TokensFile::default());
    }
    let content = std::fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read tokens file {}: {}",
            path.display(),
            e
        ))
    })?;
    let parsed: TokensFile = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!("Invalid tokens.json {}: {}", path.display(), e))
    })?;
    Ok(parsed)
}

fn save_tokens(root: &Path, tokens: &TokensFile) -> Result<()> {
    let path = tokens_path(root);
    if let Some(parent) = path.parent() {
        ensure_secret_dir(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(tokens).map_err(HostctlError::json_error)?;
    bytes.push(b'\n');
    write_secret(&path, &bytes)
}

/// SHA-256 hex digest of a token.
pub fn token_sha256(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

fn random_id() -> String {
    let mut bytes = [0u8; TOKEN_ID_LEN];
    let _ = getrandom::getrandom(&mut bytes);
    bytes
        .iter()
        .map(|b| ID_ALPHABET[(*b as usize) % ID_ALPHABET.len()] as char)
        .collect()
}

fn random_secret() -> String {
    let mut bytes = [0u8; TOKEN_SECRET_BYTES];
    let _ = getrandom::getrandom(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Validate stored/requested scopes.
pub fn validate_scopes(scopes: &[String]) -> Result<()> {
    if scopes.is_empty() {
        return Err(HostctlError::validation(
            "Token scopes must not be empty".to_string(),
        ));
    }
    for scope in scopes {
        if scope.is_empty() {
            return Err(HostctlError::validation(
                "Token scopes must not contain empty values".to_string(),
            ));
        }
        if let Some(app) = scope.strip_prefix("app:") {
            validate_name(app)?;
        } else if !matches!(scope.as_str(), "*" | "app" | "api") {
            return Err(HostctlError::validation(format!(
                "Unsupported token scope '{}'",
                scope
            )));
        }
    }
    if scopes.iter().any(|s| s == "*") && scopes.len() > 1 {
        return Err(HostctlError::validation(
            "Wildcard scope '*' must be the only scope".to_string(),
        ));
    }
    Ok(())
}

/// Convert CLI `--apps <a,b|*>` into the stored scopes list.
pub fn scopes_for_apps(apps: &str) -> Result<Vec<String>> {
    let trimmed = apps.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return Ok(vec!["*".to_string()]);
    }
    let mut scopes = vec!["app".to_string(), "api".to_string()];
    let mut seen = std::collections::BTreeSet::new();
    for raw in trimmed.split(',') {
        let app = raw.trim();
        if app.is_empty() {
            continue;
        }
        validate_name(app)?;
        if seen.insert(app.to_string()) {
            scopes.push(format!("app:{}", app));
        }
    }
    if scopes.len() == 2 {
        return Err(HostctlError::validation(
            "At least one app name or '*' must be provided".to_string(),
        ));
    }
    Ok(scopes)
}

/// Create a new token and return `(record, plaintext_token)`.
pub fn create_token(
    root: &Path,
    label: &str,
    scopes: Vec<String>,
) -> Result<(TokenRecord, String)> {
    let label = label.trim();
    if label.is_empty() || label.len() > 64 {
        return Err(HostctlError::validation(
            "Token label must be 1..=64 characters".to_string(),
        ));
    }
    validate_scopes(&scopes)?;
    let mut tokens = load_tokens(root)?;
    let mut id = random_id();
    while tokens.tokens.iter().any(|t| t.id == id) {
        id = random_id();
    }
    let secret = random_secret();
    let plaintext = format!("hctl_{}_{}", id, secret);
    let record = TokenRecord {
        id,
        label: label.to_string(),
        scopes,
        sha256: token_sha256(&plaintext),
        created_at: Utc::now().to_rfc3339(),
        last_used_at: None,
    };
    tokens.tokens.push(record.clone());
    tokens.tokens.sort_by(|a, b| a.id.cmp(&b.id));
    save_tokens(root, &tokens)?;
    Ok((record, plaintext))
}

/// Parse a token into `(id, secret)` if it matches the expected format.
pub fn parse_token(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix("hctl_")?;
    let (id, secret) = rest.split_once('_')?;
    if id.len() != TOKEN_ID_LEN
        || secret.is_empty()
        || !id.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some((id, secret))
}

/// Verify a bearer token in constant time and update `lastUsedAt`.
pub fn verify_token(root: &Path, raw: &str) -> Result<Option<TokenRecord>> {
    let Some((id, _)) = parse_token(raw.trim()) else {
        return Ok(None);
    };
    let tokens = load_tokens(root)?;
    let Some(record) = tokens.tokens.into_iter().find(|t| t.id == id) else {
        return Ok(None);
    };
    let digest = token_sha256(raw.trim());
    if !constant_time_eq(digest.as_bytes(), record.sha256.as_bytes()) {
        return Ok(None);
    }
    // `lastUsedAt` is a best-effort diagnostic; lock contention must not turn
    // a valid credential into a 409/error response. Mutations still serialize
    // on the host lock when it is available.
    let updated = match record_token_use(root, &record.id) {
        Ok(updated) => updated,
        Err(HostctlError::LockContention(_)) => None,
        Err(err) => return Err(err),
    };
    Ok(Some(updated.unwrap_or(record)))
}

/// Update `lastUsedAt` for a token (best-effort persistence).
pub fn record_token_use(root: &Path, id: &str) -> Result<Option<TokenRecord>> {
    // `lastUsedAt` is a persistent mutation, so serialize it with the host
    // lock (CONST-11); callers do not hold the lock when verifying tokens.
    let _guard = acquire_exclusive_lock(root, 0)?;
    let mut tokens = load_tokens(root)?;
    let Some(record) = tokens.tokens.iter_mut().find(|t| t.id == id) else {
        return Ok(None);
    };
    record.last_used_at = Some(Utc::now().to_rfc3339());
    let updated = record.clone();
    save_tokens(root, &tokens)?;
    Ok(Some(updated))
}

/// List all tokens, sorted by id.
pub fn list_tokens(root: &Path) -> Result<Vec<TokenRecord>> {
    Ok(load_tokens(root)?.tokens)
}

/// Revoke a token by id (exact or unique prefix) or label.
pub fn revoke_token(root: &Path, id_or_label: &str) -> Result<TokenRecord> {
    let mut tokens = load_tokens(root)?;
    let query = id_or_label.trim();
    let pos = tokens
        .tokens
        .iter()
        .position(|t| t.id == query || t.label == query)
        .or_else(|| {
            let matches: Vec<usize> = tokens
                .tokens
                .iter()
                .enumerate()
                .filter(|(_, t)| t.id.starts_with(query))
                .map(|(i, _)| i)
                .collect();
            if matches.len() == 1 {
                Some(matches[0])
            } else {
                None
            }
        })
        .ok_or_else(|| HostctlError::not_found(format!("Token '{}' not found", query)))?;
    let removed = tokens.tokens.remove(pos);
    save_tokens(root, &tokens)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn token_format_and_verification_constant_time() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let (record, plaintext) = create_token(root, "ci-web", vec!["*".into()]).unwrap();
        assert_eq!(record.id.len(), 24);
        assert!(plaintext.starts_with(&format!("hctl_{}_", record.id)));
        // The random suffix is unpadded base64url, whose alphabet includes
        // `_` and `-`, so parse via the known prefix rather than splitting.
        let rest = plaintext.strip_prefix("hctl_").unwrap();
        let (id, secret) = rest.split_once('_').unwrap();
        assert_eq!(id, record.id);
        assert_eq!(id.len(), 24);
        let decoded = URL_SAFE_NO_PAD.decode(secret).unwrap();
        assert_eq!(decoded.len(), 32);

        let stored = std::fs::read_to_string(tokens_path(root)).unwrap();
        assert!(!stored.contains(&plaintext));
        assert!(!stored.contains(secret));
        assert!(stored.contains(&token_sha256(&plaintext)));

        let verified = verify_token(root, &plaintext).unwrap().unwrap();
        assert_eq!(verified.id, record.id);
        assert!(verified.last_used_at.is_some());
        assert!(verify_token(root, &format!("{}x", plaintext)).unwrap().is_none());
        assert!(verify_token(root, "garbage").unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tokens_path(root))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn app_scoped_token_cannot_deploy_without_api_scope() {
        let temp = TempDir::new().unwrap();
        let (_, raw) = create_token(temp.path(), "scoped", vec!["app".into()]).unwrap();
        let record = verify_token(temp.path(), &raw).unwrap().unwrap();
        assert!(!record.allows_deploy("api"));
        assert!(!record.allows_deploy("other"));

        let (_, raw) = create_token(
            temp.path(),
            "api-app",
            vec!["app".into(), "api".into(), "app:api".into()],
        )
        .unwrap();
        let record = verify_token(temp.path(), &raw).unwrap().unwrap();
        assert!(record.allows_deploy("api"));
        assert!(!record.allows_deploy("other"));
    }

    #[test]
    fn scopes_for_apps_maps_wildcard_and_list() {
        assert_eq!(scopes_for_apps("*").unwrap(), vec!["*"]);
        assert_eq!(
            scopes_for_apps("api,blog").unwrap(),
            vec!["app", "api", "app:api", "app:blog"]
        );
        assert!(scopes_for_apps("../bad").is_err());
    }

    #[test]
    fn revoke_removes_token() {
        let temp = TempDir::new().unwrap();
        let (record, raw) = create_token(temp.path(), "t", vec!["*".into()]).unwrap();
        assert_eq!(list_tokens(temp.path()).unwrap().len(), 1);
        let removed = revoke_token(temp.path(), &record.id).unwrap();
        assert_eq!(removed.id, record.id);
        assert!(verify_token(temp.path(), &raw).unwrap().is_none());
        assert!(revoke_token(temp.path(), &record.id).is_err());
    }
}
