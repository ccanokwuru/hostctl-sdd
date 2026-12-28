//! Database credential generation, secret storage, per-app metadata
//! (`@runtime/databases.json`) and connection-string masking.
//!
//! Implements SPEC-06.R6, SPEC-06.R7, SPEC-06.R8 and CONST-12.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_secret_dir, write_atomic, write_secret, SECRET_DIR_MODE};
use crate::manifest::DatabaseEngine;

/// Placeholder used to mask secrets in output.
pub const MASK: &str = "********";

/// Schema version for `@runtime/databases.json`.
pub const DATABASES_METADATA_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    DATABASES_METADATA_SCHEMA_VERSION
}

/// Non-secret metadata for one provisioned app database (SPEC-06.R7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvisionedDatabase {
    pub engine: DatabaseEngine,
    pub db_name: String,
    pub username: String,
    pub created_at: String,
}

/// Contents of `@runtime/databases.json`, keyed by application name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DatabasesMetadata {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub databases: BTreeMap<String, ProvisionedDatabase>,
}

impl Default for DatabasesMetadata {
    fn default() -> Self {
        Self {
            schema_version: DATABASES_METADATA_SCHEMA_VERSION,
            databases: BTreeMap::new(),
        }
    }
}

impl DatabasesMetadata {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != DATABASES_METADATA_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported databases.json schemaVersion: {} (expected {})",
                self.schema_version, DATABASES_METADATA_SCHEMA_VERSION
            )));
        }
        for (app, entry) in &self.databases {
            if app.is_empty() {
                return Err(HostctlError::validation(
                    "databases.json contains an empty app name".to_string(),
                ));
            }
            if entry.db_name.is_empty() || entry.username.is_empty() {
                return Err(HostctlError::validation(format!(
                    "databases.json entry for '{}' is missing dbName or username",
                    app
                )));
            }
        }
        Ok(())
    }
}

/// Generate a cryptographically random 32-byte password encoded as lowercase hex
/// (64 hex characters) per SPEC-06.R6.
pub fn generate_password_hex() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to obtain cryptographically secure random bytes: {}",
            e
        ))
    })?;
    Ok(hex::encode(bytes))
}

/// Path to `@runtime/databases.json`.
pub fn metadata_path(root: &Path) -> PathBuf {
    root.join("@runtime/databases.json")
}

/// Path to the per-app secret env file (mode 0600) under `@runtime/secrets/`.
pub fn credential_path(root: &Path, app: &str) -> PathBuf {
    root.join("@runtime/secrets")
        .join(format!("db-{}.env", app))
}

/// Load `@runtime/databases.json`; a missing file yields an empty metadata set.
pub fn load_metadata(root: &Path) -> Result<DatabasesMetadata> {
    let path = metadata_path(root);
    if !path.exists() {
        return Ok(DatabasesMetadata::default());
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read databases metadata {}: {}",
            path.display(),
            e
        ))
    })?;
    let metadata: DatabasesMetadata = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!("Failed to parse databases.json: {}", e))
    })?;
    metadata.validate()?;
    Ok(metadata)
}

/// Atomically write `@runtime/databases.json`.
pub fn save_metadata(root: &Path, metadata: &DatabasesMetadata) -> Result<()> {
    metadata.validate()?;
    let mut content = serde_json::to_vec_pretty(metadata).map_err(|e| {
        HostctlError::validation(format!("Failed to serialize databases.json: {}", e))
    })?;
    content.push(b'\n');
    write_atomic(&metadata_path(root), &content)
}

/// Store the app database password in a mode-0600 file under `@runtime/secrets/`.
pub fn save_credential(root: &Path, app: &str, password: &str) -> Result<PathBuf> {
    let dir = root.join("@runtime/secrets");
    ensure_secret_dir(&dir)?;
    let path = credential_path(root, app);
    let content = format!("DATABASE_PASSWORD={}\n", password);
    write_secret(&path, content.as_bytes())?;
    Ok(path)
}

/// Load the app database password from its secret env file.
pub fn load_credential(root: &Path, app: &str) -> Result<String> {
    let path = credential_path(root, app);
    if !path.is_file() {
        return Err(HostctlError::not_found(format!(
            "Credential file not found for app '{}': {}",
            app,
            path.display()
        )));
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read credential file {}: {}",
            path.display(),
            e
        ))
    })?;
    parse_env_value(&content, "DATABASE_PASSWORD").ok_or_else(|| {
        HostctlError::validation(format!(
            "Credential file {} does not contain DATABASE_PASSWORD",
            path.display()
        ))
    })
}

/// Remove a stored credential file if present.
pub fn remove_credential(root: &Path, app: &str) -> Result<()> {
    let path = credential_path(root, app);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to remove credential file {}: {}",
                path.display(),
                e
            ))
        })?;
    }
    Ok(())
}

/// Ensure the secret directory for credentials has restrictive permissions.
pub fn ensure_credentials_dir(root: &Path) -> Result<()> {
    ensure_secret_dir(&root.join("@runtime/secrets")).map_err(|e| e)?;
    let _ = SECRET_DIR_MODE;
    Ok(())
}

/// Parse a `KEY=VALUE` line from an env file.
pub fn parse_env_value(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(&format!("{}=", key)) {
            return Some(rest.trim().to_string());
        }
    }
    None
}

/// Insert or replace a `KEY=VALUE` entry in env file contents, preserving all
/// unrelated lines/comments and producing a trailing newline.
pub fn upsert_env_value(content: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = content
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();
    let prefix = format!("{}=", key);
    let mut replaced = false;
    for line in lines.iter_mut() {
        if line.trim_start().starts_with(&prefix) {
            *line = format!("{}{}", prefix, value);
            replaced = true;
        }
    }
    if !replaced {
        lines.push(format!("{}{}", prefix, value));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Write `DATABASE_URL` into `@web-services/<app>/deployment.env` with mode 0600
/// (SPEC-06.R8). Returns `None` when the web service directory does not exist.
pub fn write_service_database_url(
    root: &Path,
    app: &str,
    database_url: &str,
) -> Result<Option<PathBuf>> {
    let service_dir = root.join("@web-services").join(app);
    if !service_dir.is_dir() {
        return Ok(None);
    }
    let env_path = service_dir.join("deployment.env");
    let existing = if env_path.exists() {
        fs::read_to_string(&env_path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read {}: {}",
                env_path.display(),
                e
            ))
        })?
    } else {
        String::new()
    };
    let updated = upsert_env_value(&existing, "DATABASE_URL", database_url);
    write_secret(&env_path, updated.as_bytes())?;
    Ok(Some(env_path))
}

/// Engine hostname on the internal `database` network (matches NetworkAlias).
pub fn engine_host(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Postgres => "postgres",
        DatabaseEngine::MariaDB => "mariadb",
    }
}

/// Default internal port for an engine.
pub fn engine_port(engine: DatabaseEngine) -> u16 {
    match engine {
        DatabaseEngine::Postgres => 5432,
        DatabaseEngine::MariaDB => 3306,
    }
}

/// URL scheme for an engine.
pub fn engine_scheme(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Postgres => "postgresql",
        DatabaseEngine::MariaDB => "mysql",
    }
}

/// Build a connection URL. The password is masked unless `show_secret` is true.
pub fn format_connection_url(
    engine: DatabaseEngine,
    db_name: &str,
    username: &str,
    password: &str,
    show_secret: bool,
) -> String {
    let shown_password = if show_secret {
        password.to_string()
    } else {
        mask_secret(password)
    };
    format!(
        "{}://{}:{}@{}:{}/{}",
        engine_scheme(engine),
        username,
        shown_password,
        engine_host(engine),
        engine_port(engine),
        db_name
    )
}

/// Mask a non-empty secret value.
pub fn mask_secret(secret: &str) -> String {
    if secret.is_empty() {
        String::new()
    } else {
        MASK.to_string()
    }
}

/// Mask the password component of any URL (`scheme://user:pass@host...`).
pub fn mask_connection_url(url: &str) -> String {
    let Some(scheme_sep) = url.find("://") else {
        return url.to_string();
    };
    let after_scheme = scheme_sep + 3;
    let rest = &url[after_scheme..];
    let Some(at_rel) = rest.find('@') else {
        return url.to_string();
    };
    let userinfo = &rest[..at_rel];
    let host_part = &rest[at_rel + 1..];
    match userinfo.find(':') {
        Some(colon) => {
            let user = &userinfo[..colon];
            format!("{}{}:{}@{}", &url[..after_scheme], user, MASK, host_part)
        }
        None => url.to_string(),
    }
}

/// Mask all credential-looking values in an env file for display.
pub fn mask_env_content(content: &str) -> String {
    let mut out = Vec::new();
    for line in content.lines() {
        if let Some((key, value)) = line.split_once('=') {
            let upper = key.to_ascii_uppercase();
            let is_secret = upper.contains("PASSWORD")
                || upper.contains("SECRET")
                || upper.contains("TOKEN")
                || upper.contains("KEY")
                || upper == "DATABASE_URL";
            if is_secret && !value.is_empty() {
                if upper == "DATABASE_URL" {
                    out.push(format!("{}={}", key, mask_connection_url(value)));
                } else {
                    out.push(format!("{}={}", key, MASK));
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    out.join("\n")
}

/// Result of a connection lookup, already masked according to `show_secret`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub app: String,
    pub engine: DatabaseEngine,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub url: String,
    pub masked: bool,
}

/// Build `ConnectionInfo` from metadata and password.
pub fn build_connection_info(
    app: &str,
    entry: &ProvisionedDatabase,
    password: &str,
    show_secret: bool,
) -> ConnectionInfo {
    let shown_password = if show_secret {
        password.to_string()
    } else {
        mask_secret(password)
    };
    ConnectionInfo {
        app: app.to_string(),
        engine: entry.engine,
        host: engine_host(entry.engine).to_string(),
        port: engine_port(entry.engine),
        database: entry.db_name.clone(),
        username: entry.username.clone(),
        password: shown_password,
        url: format_connection_url(
            entry.engine,
            &entry.db_name,
            &entry.username,
            password,
            show_secret,
        ),
        masked: !show_secret,
    }
}

/// Current UTC timestamp in RFC3339 seconds precision.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Default database and role names for an app (SPEC-06.R6).
///
/// `<app>_db` / `<app>_user`, with hyphens normalized to underscores so the
/// identifiers remain valid, unquoted SQL names.
pub fn default_db_names(app: &str) -> (String, String) {
    let normalized = app.replace('-', "_");
    (format!("{}_db", normalized), format!("{}_user", normalized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn generated_password_is_64_hex_chars_and_random() {
        let a = generate_password_hex().unwrap();
        let b = generate_password_hex().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn connection_url_masks_password_by_default() {
        let url = format_connection_url(
            DatabaseEngine::Postgres,
            "api_db",
            "api_user",
            "supersecret",
            false,
        );
        assert!(!url.contains("supersecret"));
        assert_eq!(url, "postgresql://api_user:********@postgres:5432/api_db");

        let shown = format_connection_url(
            DatabaseEngine::Postgres,
            "api_db",
            "api_user",
            "supersecret",
            true,
        );
        assert!(shown.contains("supersecret"));
    }

    #[test]
    fn masks_password_in_arbitrary_urls() {
        let masked = mask_connection_url("postgresql://user:secret@host:5432/db");
        assert_eq!(masked, "postgresql://user:********@host:5432/db");
        assert!(!masked.contains("secret"));
    }

    #[test]
    fn metadata_round_trip_and_no_secret_fields() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let mut meta = DatabasesMetadata::default();
        meta.databases.insert(
            "api".to_string(),
            ProvisionedDatabase {
                engine: DatabaseEngine::Postgres,
                db_name: "api_db".to_string(),
                username: "api_user".to_string(),
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
        );
        save_metadata(root, &meta).unwrap();
        let loaded = load_metadata(root).unwrap();
        assert_eq!(loaded, meta);
        let raw = fs::read_to_string(metadata_path(root)).unwrap();
        assert!(!raw.contains("password"));
    }

    #[test]
    fn credential_file_is_private_and_round_trips() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let path = save_credential(root, "api", "abc123").unwrap();
        assert!(path.is_file());
        assert_eq!(load_credential(root, "api").unwrap(), "abc123");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn upsert_env_value_preserves_other_lines() {
        let existing = "FOO=bar\nDATABASE_URL=old\n# comment\n";
        let updated = upsert_env_value(existing, "DATABASE_URL", "postgresql://new");
        assert!(updated.contains("FOO=bar"));
        assert!(updated.contains("DATABASE_URL=postgresql://new"));
        assert!(!updated.contains("old"));
        assert!(updated.contains("# comment"));
        assert!(updated.ends_with('\n'));
    }

    #[test]
    fn default_names_normalize_hyphens() {
        assert_eq!(
            default_db_names("api"),
            ("api_db".to_string(), "api_user".to_string())
        );
        assert_eq!(
            default_db_names("my-api"),
            ("my_api_db".to_string(), "my_api_user".to_string())
        );
    }

    #[test]
    fn mask_env_content_hides_secrets() {
        let masked = mask_env_content("FOO=bar\nPOSTGRES_PASSWORD=secret\nDATABASE_URL=postgresql://u:p@h/db\n");
        assert!(masked.contains("FOO=bar"));
        assert!(!masked.contains("secret"));
        assert!(!masked.contains(":p@"));
        assert!(masked.contains("********"));
    }
}
