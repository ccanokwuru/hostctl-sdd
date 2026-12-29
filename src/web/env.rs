//! Masked `.env` editor helpers (SPEC-09.R12–R13).
//!
//! Environment files are always written atomically with mode 0600. HTML views
//! mask values by default; this module only handles parsing/merging.

use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::write_secret;
use crate::manifest::validate_name;

/// Resolve the env file path for an app (`@web-services/<name>/deployment.env`
/// or `@statics/<name>/deployment.env`).
pub fn env_file_path(root: &Path, app: &str) -> Result<PathBuf> {
    validate_name(app)?;
    let svc = root.join("@web-services").join(app).join("deployment.env");
    if root.join("@web-services").join(app).join("app.json").is_file() {
        return Ok(svc);
    }
    let stat = root.join("@statics").join(app).join("deployment.env");
    if root.join("@statics").join(app).join("app.json").is_file() {
        return Ok(stat);
    }
    Err(HostctlError::not_found(format!(
        "App '{}' not found under @statics or @web-services",
        app
    )))
}

/// Parse `KEY=VALUE` lines, ignoring blank lines and comments.
pub fn parse_env(content: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let value = value.trim();
            // Preserve simple quoted values by stripping matching outer quotes.
            let value = if value.len() >= 2
                && ((value.starts_with('"') && value.ends_with('"'))
                    || (value.starts_with('\'') && value.ends_with('\'')))
            {
                &value[1..value.len() - 1]
            } else {
                value
            };
            entries.push((key.to_string(), value.to_string()));
        }
    }
    entries
}

/// Read an env file if it exists.
pub fn read_env(path: &Path) -> Result<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path)
        .map_err(|e| HostctlError::io_error(format!("Failed to read {}: {}", path.display(), e)))
}

/// Serialize entries as `KEY=VALUE` lines.
pub fn render_env(entries: &[(String, String)]) -> String {
    let mut out = String::new();
    for (key, value) in entries {
        out.push_str(key);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    }
    out
}

/// Validate an env key and single-line value.
pub fn validate_env_entry(key: &str, value: &str) -> Result<()> {
    let valid_key = !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .enumerate()
            .all(|(i, b)| {
                if i == 0 {
                    b.is_ascii_alphabetic() || b == b'_'
                } else {
                    b.is_ascii_alphanumeric() || b == b'_'
                }
            });
    if !valid_key {
        return Err(HostctlError::validation(format!(
            "Invalid environment variable name '{}'",
            key
        )));
    }
    if value.contains('\n') || value.contains('\r') {
        return Err(HostctlError::validation(format!(
            "Environment value for '{}' must be a single line",
            key
        )));
    }
    Ok(())
}

/// Write env content atomically with mode 0600.
pub fn write_env(path: &Path, content: &str) -> Result<()> {
    write_secret(path, content.as_bytes())
}

/// Merge masked form updates with existing entries.
///
/// Empty or `••••` values preserve the existing value; new keys are appended.
pub fn merge_updates(
    existing: Vec<(String, String)>,
    updates: Vec<(String, String)>,
) -> Result<Vec<(String, String)>> {
    let mut result = existing;
    for (key, value) in updates {
        if value.is_empty() || value == "••••" {
            continue;
        }
        validate_env_entry(&key, &value)?;
        if let Some((_, slot)) = result.iter_mut().find(|(k, _)| *k == key) {
            *slot = value;
        } else {
            result.push((key, value));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parse_and_merge_preserves_masked_values() {
        let parsed = parse_env("# comment\nA=1\nB=\"two\"\n\nC='three'\n");
        assert_eq!(
            parsed,
            vec![
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "two".to_string()),
                ("C".to_string(), "three".to_string()),
            ]
        );
        let merged = merge_updates(
            parsed,
            vec![
                ("A".to_string(), "••••".to_string()),
                ("C".to_string(), "".to_string()),
                ("D".to_string(), "new".to_string()),
            ],
        )
        .unwrap();
        assert_eq!(
            merged,
            vec![
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "two".to_string()),
                ("C".to_string(), "three".to_string()),
                ("D".to_string(), "new".to_string()),
            ]
        );
    }

    #[test]
    fn write_env_is_0600_on_unix() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("deployment.env");
        write_env(&path, "SECRET=abc\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "SECRET=abc\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rejects_invalid_keys_and_multiline_values() {
        assert!(validate_env_entry("GOOD_KEY", "value").is_ok());
        assert!(validate_env_entry("1BAD", "value").is_err());
        assert!(validate_env_entry("BAD-KEY", "value").is_err());
        assert!(validate_env_entry("KEY", "a\nb").is_err());
    }
}
