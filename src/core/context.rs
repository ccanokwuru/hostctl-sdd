//! HostContext - Shared state for CLI commands and Web UI
//!
//! Provides a unified context with resolved root, loaded config, and lock guard.

use std::path::{Path, PathBuf};

use crate::core::config::{load_host_config, resolve_hostctl_root, HostConfig};
use crate::core::errors::{HostctlError, Result};
use crate::core::lock::{acquire_exclusive_lock, acquire_shared_lock, LockGuard, LockType, DEFAULT_LOCK_TIMEOUT_SECS};
use crate::runtime::Runtime;

/// Shared context for hostctl operations
pub struct HostContext {
    /// Resolved HOSTCTL_ROOT
    pub root: PathBuf,
    /// Loaded and validated host configuration
    pub config: HostConfig,
    /// Lock guard (held for duration of command)
    pub _lock: LockGuard,
}

impl HostContext {
    /// Create a new context for mutating operations (exclusive lock)
    pub fn new(cli_root: Option<&Path>, lock_timeout: u64) -> Result<Self> {
        let root = resolve_hostctl_root(cli_root)?;
        let config = load_host_config(&root)?;
        let lock = acquire_exclusive_lock(&root, lock_timeout)?;

        Ok(Self {
            root,
            config,
            _lock: lock,
        })
    }

    /// Create a new context for read-only operations (shared lock)
    pub fn new_readonly(cli_root: Option<&Path>, lock_timeout: u64) -> Result<Self> {
        let root = resolve_hostctl_root(cli_root)?;
        let config = load_host_config(&root)?;
        let lock = acquire_shared_lock(&root, lock_timeout)?;

        Ok(Self {
            root,
            config,
            _lock: lock,
        })
    }

    /// Create a context without locking (for commands that don't need it)
    /// Use with caution - only for truly read-only operations that don't
    /// require consistent state.
    pub fn new_unlocked(cli_root: Option<&Path>) -> Result<Self> {
        use std::fs::OpenOptions;

        let root = resolve_hostctl_root(cli_root)?;
        let config = load_host_config(&root)?;

        // Create a guard that holds an unlocked handle (no OS lock acquired).
        let lock_path = root.join("@runtime/locks/hostctl.lock");
        if let Some(parent) = lock_path.parent() {
            crate::core::fs::ensure_dir(parent, crate::core::fs::SECRET_DIR_MODE)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| HostctlError::io_error(format!("Failed to open lock file: {}", e)))?;

        let lock = crate::core::lock::LockGuard {
            file,
            path: lock_path,
            lock_type: crate::core::lock::LockType::Shared,
        };

        Ok(Self {
            root,
            config,
            _lock: lock,
        })
    }

    /// Get the static apps directory
    pub fn statics_dir(&self) -> PathBuf {
        self.root.join("@statics")
    }

    /// Get the web services directory
    pub fn web_services_dir(&self) -> PathBuf {
        self.root.join("@web-services")
    }

    /// Get the infrastructure databases directory
    pub fn infrastructure_databases_dir(&self) -> PathBuf {
        self.root.join("@infrastructure/databases")
    }

    /// Get the networks directory
    pub fn networks_dir(&self) -> PathBuf {
        self.root.join("@networks")
    }

    /// Get the config directory
    pub fn config_dir(&self) -> PathBuf {
        self.root.join("@config")
    }

    /// Get the generated config directory
    pub fn generated_config_dir(&self) -> PathBuf {
        self.root.join("@config/generated")
    }

    /// Get the auth directory
    pub fn auth_dir(&self) -> PathBuf {
        self.root.join("@config/auth")
    }

    /// Get the data directory
    pub fn data_dir(&self) -> PathBuf {
        self.root.join("@data")
    }

    /// Get the runtime directory
    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("@runtime")
    }

    /// Get the registry file path
    pub fn registry_path(&self) -> PathBuf {
        self.root.join("@runtime/registry.json")
    }

    /// Get the ports file path
    pub fn ports_path(&self) -> PathBuf {
        self.root.join("@runtime/ports.json")
    }

    /// Get the databases file path
    pub fn databases_path(&self) -> PathBuf {
        self.root.join("@runtime/databases.json")
    }

    /// Get the lock file path
    pub fn lock_path(&self) -> PathBuf {
        self.root.join("@runtime/locks/hostctl.lock")
    }

    /// Resolve the configured OCI runtime backend.
    pub fn runtime(&self) -> Runtime {
        self.config.runtime.resolve()
    }

    /// Get the generated systemd units staging directory.
    pub fn units_dir(&self) -> PathBuf {
        self.root.join("@units")
    }

    /// Get the network units directory.
    pub fn units_networks_dir(&self) -> PathBuf {
        self.root.join("@units/networks")
    }

    /// Get the volume units directory.
    pub fn units_volumes_dir(&self) -> PathBuf {
        self.root.join("@units/volumes")
    }

    /// Get the service units directory.
    pub fn units_services_dir(&self) -> PathBuf {
        self.root.join("@units/services")
    }

    /// Backwards-compatible alias for [`HostContext::units_dir`].
    pub fn quadlet_dir(&self) -> PathBuf {
        self.units_dir()
    }

    /// Backwards-compatible alias for [`HostContext::units_networks_dir`].
    pub fn quadlet_networks_dir(&self) -> PathBuf {
        self.units_networks_dir()
    }

    /// Backwards-compatible alias for [`HostContext::units_volumes_dir`].
    pub fn quadlet_volumes_dir(&self) -> PathBuf {
        self.units_volumes_dir()
    }

    /// Backwards-compatible alias for [`HostContext::units_services_dir`].
    pub fn quadlet_services_dir(&self) -> PathBuf {
        self.units_services_dir()
    }

    /// Get the bin directory
    pub fn bin_dir(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// Get a static app directory
    pub fn static_app_dir(&self, name: &str) -> PathBuf {
        self.statics_dir().join(name)
    }

    /// Get a web service directory
    pub fn web_service_dir(&self, name: &str) -> PathBuf {
        self.web_services_dir().join(name)
    }

    /// Get a database engine directory
    pub fn database_engine_dir(&self, engine: &str) -> PathBuf {
        self.infrastructure_databases_dir().join(engine)
    }

    /// Get a network manifest path
    pub fn network_manifest_path(&self, name: &str) -> PathBuf {
        self.networks_dir().join(format!("{}.json", name))
    }

    /// Get the base Caddyfile path
    pub fn caddyfile_path(&self) -> PathBuf {
        self.config_dir().join("Caddyfile")
    }

    /// Get the generated routes.caddy path
    pub fn routes_caddy_path(&self) -> PathBuf {
        self.generated_config_dir().join("routes.caddy")
    }

    /// Get the backup routes.caddy path
    pub fn routes_caddy_backup_path(&self) -> PathBuf {
        self.generated_config_dir().join("routes.caddy.bak")
    }

    /// Get the users.json path
    pub fn users_path(&self) -> PathBuf {
        self.auth_dir().join("users.json")
    }

    /// Get the tokens.json path
    pub fn tokens_path(&self) -> PathBuf {
        self.auth_dir().join("tokens.json")
    }

    /// Get Caddy data directory
    pub fn caddy_data_dir(&self) -> PathBuf {
        self.data_dir().join("caddy")
    }

    /// Get Caddy config directory
    pub fn caddy_config_dir(&self) -> PathBuf {
        self.data_dir().join("caddy-config")
    }

    /// Get PostgreSQL data directory
    pub fn postgres_data_dir(&self) -> PathBuf {
        self.data_dir().join("postgres")
    }

    /// Get MariaDB data directory
    pub fn mariadb_data_dir(&self) -> PathBuf {
        self.data_dir().join("mariadb")
    }

    /// Get backups directory
    pub fn backups_dir(&self) -> PathBuf {
        self.data_dir().join("backups")
    }

    /// Get PostgreSQL backups directory
    pub fn postgres_backups_dir(&self) -> PathBuf {
        self.backups_dir().join("postgres")
    }

    /// Get MariaDB backups directory
    pub fn mariadb_backups_dir(&self) -> PathBuf {
        self.backups_dir().join("mariadb")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use crate::core::config::{save_host_config, HostConfig};

    #[test]
    fn test_host_context_paths() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Create config dir and host.json
        std::fs::create_dir_all(root.join("@config")).unwrap();
        let config = HostConfig::with_email("test@example.com".to_string());
        save_host_config(root, &config).unwrap();

        let ctx = HostContext::new_unlocked(Some(root)).unwrap();

        assert_eq!(ctx.root, root);
        assert_eq!(ctx.statics_dir(), root.join("@statics"));
        assert_eq!(ctx.web_services_dir(), root.join("@web-services"));
        assert_eq!(ctx.config_dir(), root.join("@config"));
        assert_eq!(ctx.registry_path(), root.join("@runtime/registry.json"));
    }
}