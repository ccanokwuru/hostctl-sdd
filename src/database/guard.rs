//! Low-RAM second-engine guard (SPEC-06.R3) and destructive-operation
//! confirmation gate helpers (CONST-13, SPEC-07 exit code 8).

use std::fs;
use std::path::Path;

use tracing::warn;

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{DatabaseEngine, DatabaseEngineManifest};

/// Hosts below this total RAM require `--force` for a second DB engine.
pub const LOW_RAM_THRESHOLD_MB: u64 = 1536;

/// Detect total system RAM in MB. Returns `None` on platforms/filesystems where
/// `/proc/meminfo` is unavailable.
pub fn detect_total_ram_mb() -> Option<u64> {
    let content = fs::read_to_string("/proc/meminfo").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())?;
            return Some(kb / 1024);
        }
    }
    None
}

/// Enforce `--yes --confirm <expected>` for destructive DB commands.
pub fn validate_destructive_confirmation(
    yes: bool,
    confirm: Option<&str>,
    expected: &str,
    action: &str,
) -> Result<()> {
    if !yes || confirm != Some(expected) {
        return Err(HostctlError::confirmation_required(format!(
            "{} requires --yes --confirm <{}>",
            action, expected
        )));
    }
    Ok(())
}

/// Alias used by CLI handlers/tests.
pub fn validate_confirmation(
    yes: bool,
    confirm: Option<&str>,
    expected: &str,
    action: &str,
) -> Result<()> {
    validate_destructive_confirmation(yes, confirm, expected, action)
}

/// Inspect enabled DB engine manifests under `@infrastructure/databases/`.
/// Syntax errors are returned so callers fail closed.
pub(crate) fn enabled_engine_manifests(root: &Path) -> Result<Vec<DatabaseEngineManifest>> {
    let dir = root.join("@infrastructure/databases");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read databases directory {}: {}",
                dir.display(),
                e
            ))
        })?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let app_json = path.join("app.json");
        if !app_json.is_file() {
            continue;
        }
        let content = fs::read_to_string(&app_json).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read database manifest {}: {}",
                app_json.display(),
                e
            ))
        })?;
        let manifest: DatabaseEngineManifest = serde_json::from_str(&content).map_err(|e| {
            HostctlError::validation(format!(
                "Invalid database manifest {}: {}",
                app_json.display(),
                e
            ))
        })?;
        manifest.validate_syntax()?;
        if manifest.base.enabled {
            out.push(manifest);
        }
    }
    Ok(out)
}

/// Check whether enabling `engine` would run a second DB engine on a low-RAM
/// host (SPEC-06.R3).
///
/// `total_ram_mb` is injectable for deterministic unit tests; pass `None` in
/// production after calling [`detect_total_ram_mb`].
pub fn check_second_engine_guard(
    root: &Path,
    engine: DatabaseEngine,
    force: bool,
    total_ram_mb: Option<u64>,
) -> Result<Option<String>> {
    let ram_mb = match total_ram_mb {
        Some(ram) => ram,
        None => return Ok(None),
    };
    if ram_mb >= LOW_RAM_THRESHOLD_MB {
        return Ok(None);
    }

    // Re-installing an already enabled engine is not enabling a second engine.
    let target_enabled = root
        .join("@infrastructure/databases")
        .join(engine.as_str())
        .join("app.json")
        .is_file()
        && enabled_engine_manifests(root)?
            .iter()
            .any(|m| m.engine == engine);
    if target_enabled {
        return Ok(None);
    }

    let others: Vec<String> = enabled_engine_manifests(root)?
        .into_iter()
        .filter(|m| m.engine != engine)
        .map(|m| m.base.name)
        .collect();

    if others.is_empty() {
        return Ok(None);
    }

    let warning = format!(
        "Low-RAM host detected ({} MB < {} MB) with database engine '{}' already enabled; running a second database engine requires --force (SPEC-06.R3)",
        ram_mb,
        LOW_RAM_THRESHOLD_MB,
        others.join(", ")
    );

    if !force {
        return Err(HostctlError::validation(warning));
    }

    warn!("{}", warning);
    Ok(Some(warning))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::save_engine_manifest;
    use tempfile::TempDir;

    #[test]
    fn confirmation_requires_both_yes_and_matching_confirm() {
        let missing_yes = validate_confirmation(false, Some("app"), "app", "drop").unwrap_err();
        assert_eq!(missing_yes.exit_code(), 8);
        let missing_confirm = validate_confirmation(true, None, "app", "drop").unwrap_err();
        assert_eq!(missing_confirm.exit_code(), 8);
        let wrong = validate_confirmation(true, Some("other"), "app", "drop").unwrap_err();
        assert_eq!(wrong.exit_code(), 8);
        assert!(validate_confirmation(true, Some("app"), "app", "drop").is_ok());
    }

    #[test]
    fn second_engine_guard_blocks_low_ram_without_force() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let postgres = crate::database::postgres::default_manifest();
        save_engine_manifest(root, &postgres).unwrap();

        let err = check_second_engine_guard(root, DatabaseEngine::MariaDB, false, Some(1024))
            .unwrap_err();
        assert!(err.to_string().contains("--force"));

        let warning =
            check_second_engine_guard(root, DatabaseEngine::MariaDB, true, Some(1024)).unwrap();
        assert!(warning.is_some());

        // Plenty of RAM requires no force.
        assert!(
            check_second_engine_guard(root, DatabaseEngine::MariaDB, false, Some(2048))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn second_engine_guard_allows_first_engine_and_reinstall() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        assert!(
            check_second_engine_guard(root, DatabaseEngine::Postgres, false, Some(1024))
                .unwrap()
                .is_none()
        );
        let postgres = crate::database::postgres::default_manifest();
        save_engine_manifest(root, &postgres).unwrap();
        assert!(
            check_second_engine_guard(root, DatabaseEngine::Postgres, false, Some(1024))
                .unwrap()
                .is_none()
        );
    }
}
