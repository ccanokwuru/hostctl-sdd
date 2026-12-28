//! Atomic Caddy route staging, validation, swap, and reload pipeline
//! (SPEC-04.R8, CONST-08, CONST-11).

use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{
    copy_atomic, ensure_dir_default, remove_file_if_exists, rename_replace, write_atomic,
};
use crate::discovery::scanner::DiscoveryManager;
use crate::discovery::validate_conflicts;
use crate::networking::ports::load_ports;
use crate::routing::caddy::{CaddyCli, CONTAINER_STAGING_ROUTES_PATH};
use crate::routing::compiler::RoutingGenerator;

pub const STAGING_ROUTES_FILENAME: &str = "routes.caddy.tmp";
pub const ACTIVE_ROUTES_FILENAME: &str = "routes.caddy";
pub const BACKUP_ROUTES_FILENAME: &str = "routes.caddy.bak";

/// Path to `@config/generated/routes.caddy.tmp`.
pub fn staging_routes_path(root: &Path) -> PathBuf {
    root.join("@config/generated").join(STAGING_ROUTES_FILENAME)
}

/// Path to `@config/generated/routes.caddy`.
pub fn active_routes_path(root: &Path) -> PathBuf {
    root.join("@config/generated").join(ACTIVE_ROUTES_FILENAME)
}

/// Path to `@config/generated/routes.caddy.bak`.
pub fn backup_routes_path(root: &Path) -> PathBuf {
    root.join("@config/generated").join(BACKUP_ROUTES_FILENAME)
}

/// Scan authoritative manifests, validate cross-manifest conflicts, and compile
/// deterministic `routes.caddy` content. Read-only: nothing is written.
pub fn compile_routes_from_root(root: &Path) -> Result<String> {
    let discovered = DiscoveryManager::scan(root)?;
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())?;
    RoutingGenerator::compile_discovered(&discovered)
}

/// Write compiled routes to the staging file using an atomic write.
pub fn write_staging(root: &Path, compiled: &str) -> Result<PathBuf> {
    let generated_dir = root.join("@config/generated");
    ensure_dir_default(&generated_dir)?;
    let staging = staging_routes_path(root);
    write_atomic(&staging, compiled.as_bytes())?;
    Ok(staging)
}

fn as_caddy_failure(err: HostctlError, context: &str) -> HostctlError {
    match err {
        HostctlError::CaddyReloadFailed(message) => {
            HostctlError::caddy_reload_failed(format!("{}: {}", context, message))
        }
        other => HostctlError::caddy_reload_failed(format!("{}: {}", context, other)),
    }
}

/// Compile-to-staging and run `caddy validate` against the staging file.
/// The live `routes.caddy` is never touched.
pub async fn validate_routes(
    root: &Path,
    compiled: &str,
    caddy: &dyn CaddyCli,
) -> Result<()> {
    let staging = write_staging(root, compiled)?;
    if let Err(err) = caddy.validate(CONTAINER_STAGING_ROUTES_PATH).await {
        let _ = remove_file_if_exists(&staging);
        return Err(as_caddy_failure(err, "Caddy validation failed"));
    }
    Ok(())
}

/// Full SPEC-04.R8 pipeline:
/// stage -> validate -> backup active -> atomic rename -> reload.
/// On reload failure, restore the last known-good backup, reload Caddy again,
/// and return exit code 7 (`CaddyReloadFailed`).
pub async fn apply_routes(
    root: &Path,
    compiled: &str,
    caddy: &dyn CaddyCli,
) -> Result<()> {
    let staging = write_staging(root, compiled)?;

    if let Err(err) = caddy.validate(CONTAINER_STAGING_ROUTES_PATH).await {
        let _ = remove_file_if_exists(&staging);
        return Err(as_caddy_failure(
            err,
            "Caddy validation failed; live routes unchanged",
        ));
    }

    let active = active_routes_path(root);
    let backup = backup_routes_path(root);
    let had_active = active.exists();

    if had_active {
        copy_atomic(&active, &backup)?;
    }

    rename_replace(&staging, &active)?;

    if let Err(reload_err) = caddy.reload().await {
        let restore_result = if had_active {
            copy_atomic(&backup, &active)
        } else {
            remove_file_if_exists(&active)
        };

        let restore_reload = caddy.reload().await;
        let mut message = format!(
            "Caddy reload failed; {} (restore reload: {})",
            match restore_result {
                Ok(()) => "previous routes restored".to_string(),
                Err(e) => format!("failed to restore previous routes: {}", e),
            },
            match restore_reload {
                Ok(()) => "ok".to_string(),
                Err(e) => format!("failed: {}", e),
            }
        );
        if let HostctlError::CaddyReloadFailed(inner) = reload_err {
            message = format!("{}: {}", inner, message);
        }
        return Err(HostctlError::caddy_reload_failed(message));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::routing::caddy::MockCaddyCli;
    use tempfile::TempDir;

    #[tokio::test]
    async fn validation_failure_leaves_live_routes_untouched_exit_7() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let generated = root.join("@config/generated");
        fs::create_dir_all(&generated).unwrap();
        let active = active_routes_path(root);
        fs::write(&active, "old live routes\n").unwrap();

        let caddy = MockCaddyCli::new();
        caddy.fail_next_validations(1);

        let err = apply_routes(root, "new invalid routes\n", &caddy)
            .await
            .unwrap_err();
        assert_eq!(err.exit_code(), 7);
        assert_eq!(fs::read_to_string(&active).unwrap(), "old live routes\n");
        assert!(!staging_routes_path(root).exists());
        assert!(!backup_routes_path(root).exists());
        assert_eq!(caddy.reload_call_count(), 0);
        assert_eq!(
            caddy.validate_calls(),
            vec![CONTAINER_STAGING_ROUTES_PATH.to_string()]
        );
    }

    #[tokio::test]
    async fn reload_failure_restores_previous_routes_and_exits_7() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let generated = root.join("@config/generated");
        fs::create_dir_all(&generated).unwrap();
        let active = active_routes_path(root);
        fs::write(&active, "old live routes\n").unwrap();

        let caddy = MockCaddyCli::new();
        caddy.fail_next_reloads(1);

        let err = apply_routes(root, "new live routes\n", &caddy)
            .await
            .unwrap_err();
        assert_eq!(err.exit_code(), 7);
        assert_eq!(fs::read_to_string(&active).unwrap(), "old live routes\n");
        assert_eq!(
            fs::read_to_string(backup_routes_path(root)).unwrap(),
            "old live routes\n"
        );
        assert_eq!(caddy.reload_call_count(), 2);
    }

    #[tokio::test]
    async fn successful_apply_preserves_backup_and_swaps_active() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let generated = root.join("@config/generated");
        fs::create_dir_all(&generated).unwrap();
        let active = active_routes_path(root);
        fs::write(&active, "old live routes\n").unwrap();

        let caddy = MockCaddyCli::new();
        apply_routes(root, "new live routes\n", &caddy)
            .await
            .unwrap();

        assert_eq!(fs::read_to_string(&active).unwrap(), "new live routes\n");
        assert_eq!(
            fs::read_to_string(backup_routes_path(root)).unwrap(),
            "old live routes\n"
        );
        assert!(!staging_routes_path(root).exists());
        assert_eq!(caddy.reload_call_count(), 1);
    }

    #[tokio::test]
    async fn validate_routes_does_not_touch_active_file() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let generated = root.join("@config/generated");
        fs::create_dir_all(&generated).unwrap();
        let active = active_routes_path(root);
        fs::write(&active, "old live routes\n").unwrap();

        let caddy = MockCaddyCli::new();
        validate_routes(root, "candidate\n", &caddy).await.unwrap();
        assert_eq!(fs::read_to_string(&active).unwrap(), "old live routes\n");
        assert_eq!(
            fs::read_to_string(staging_routes_path(root)).unwrap(),
            "candidate\n"
        );
        assert_eq!(caddy.reload_call_count(), 0);
    }
}
