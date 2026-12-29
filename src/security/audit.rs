//! JSONL audit log at `@runtime/audit.log` (SPEC-09.R14).
//!
//! Records timestamp, actor (`cli` / `ui:<user>` / `token:<label>`), action,
//! target, and outcome. Callers must never pass secret values or tokens.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use chrono::Utc;
use serde::Serialize;

use crate::core::errors::Result;
use crate::core::fs::{ensure_dir_default, rename_replace};

const MAX_AUDIT_BYTES: u64 = 1_048_576;

#[derive(Debug, Serialize)]
struct AuditEntry<'a> {
    timestamp: String,
    actor: &'a str,
    action: &'a str,
    target: &'a str,
    outcome: &'a str,
}

/// Append one audit record, rotating `audit.log` to `audit.log.1` at 1 MiB.
pub fn audit(root: &Path, actor: &str, action: &str, target: &str, outcome: &str) -> Result<()> {
    let dir = root.join("@runtime");
    ensure_dir_default(&dir)?;
    let path = dir.join("audit.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_AUDIT_BYTES {
            let rotated = dir.join("audit.log.1");
            let _ = rename_replace(&path, &rotated);
        }
    }
    let entry = AuditEntry {
        timestamp: Utc::now().to_rfc3339(),
        actor,
        action,
        target,
        outcome,
    };
    let line = serde_json::to_string(&entry).map_err(crate::core::errors::HostctlError::json_error)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| {
            crate::core::errors::HostctlError::io_error(format!(
                "Failed to open audit log {}: {}",
                path.display(),
                e
            ))
        })?;
    writeln!(file, "{}", line)
        .map_err(|e| crate::core::errors::HostctlError::io_error(format!("Failed to write audit log: {}", e)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn writes_jsonl_without_secrets() {
        let temp = TempDir::new().unwrap();
        audit(temp.path(), "ui:admin", "settings.update", "host.json", "ok").unwrap();
        audit(temp.path(), "token:ci", "deploy", "web", "ok").unwrap();
        let content = std::fs::read_to_string(temp.path().join("@runtime/audit.log")).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["actor"], "ui:admin");
        assert_eq!(first["action"], "settings.update");
        assert_eq!(first["target"], "host.json");
        assert_eq!(first["outcome"], "ok");
        assert!(first["timestamp"].is_string());
    }
}
