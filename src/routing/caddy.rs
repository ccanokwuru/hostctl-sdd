//! Caddy CLI adapter and mock implementation (SPEC-04, CONST-10).
//!
//! All container calls use explicit argument arrays; no shell interpolation.

use std::sync::Mutex;

use async_trait::async_trait;

use crate::core::errors::{HostctlError, Result};
use crate::runtime::{runtime_env_vars, Runtime};

/// Default Caddy container name (SPEC-04).
pub const CADDY_CONTAINER_NAME: &str = "hostctl-caddy";
/// Base Caddyfile path inside the Caddy container.
pub const CONTAINER_CADDYFILE_PATH: &str = "/etc/caddy/Caddyfile";
/// Staging routes path inside the Caddy container.
pub const CONTAINER_STAGING_ROUTES_PATH: &str = "/etc/caddy/generated/routes.caddy.tmp";

/// Abstraction over `caddy validate` and `caddy reload`.
#[async_trait]
pub trait CaddyCli: Send + Sync {
    /// Validate a Caddyfile path inside the Caddy container without touching
    /// the active configuration.
    async fn validate(&self, config_path: &str) -> Result<()>;

    /// Reload the active Caddy configuration (`/etc/caddy/Caddyfile`).
    async fn reload(&self) -> Result<()>;
}

/// Real adapter invoking `<runtime> exec hostctl-caddy caddy ...`.
#[derive(Debug, Clone)]
pub struct RealCaddyCli {
    container: String,
    caddyfile_path: String,
    runtime: Runtime,
}

impl RealCaddyCli {
    pub fn new(runtime: &Runtime) -> Self {
        Self {
            container: CADDY_CONTAINER_NAME.to_string(),
            caddyfile_path: CONTAINER_CADDYFILE_PATH.to_string(),
            runtime: runtime.clone(),
        }
    }

    pub fn podman() -> Self {
        Self::new(&Runtime::podman())
    }

    pub fn with_container(container: impl Into<String>, runtime: &Runtime) -> Self {
        Self {
            container: container.into(),
            caddyfile_path: CONTAINER_CADDYFILE_PATH.to_string(),
            runtime: runtime.clone(),
        }
    }

    fn command(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(self.runtime.binary());
        for (key, value) in runtime_env_vars(&self.runtime) {
            cmd.env(key, value);
        }
        cmd
    }
}

impl Default for RealCaddyCli {
    fn default() -> Self {
        Self::podman()
    }
}

#[async_trait]
impl CaddyCli for RealCaddyCli {
    async fn validate(&self, config_path: &str) -> Result<()> {
        let output = self
            .command()
            .args([
                "exec",
                &self.container,
                "caddy",
                "validate",
                "--adapter",
                "caddyfile",
                "--config",
                config_path,
            ])
            .output()
            .await
            .map_err(|e| {
                HostctlError::caddy_reload_failed(format!(
                    "Failed to run {} exec for caddy validate: {}",
                    self.runtime.binary(),
                    e
                ))
            })?;

        if output.status.success() {
            Ok(())
        } else {
            Err(HostctlError::caddy_reload_failed(format!(
                "caddy validate failed (exit {}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    async fn reload(&self) -> Result<()> {
        let output = self
            .command()
            .args([
                "exec",
                &self.container,
                "caddy",
                "reload",
                "--config",
                &self.caddyfile_path,
            ])
            .output()
            .await
            .map_err(|e| {
                HostctlError::caddy_reload_failed(format!(
                    "Failed to run {} exec for caddy reload: {}",
                    self.runtime.binary(),
                    e
                ))
            })?;

        if output.status.success() {
            Ok(())
        } else {
            Err(HostctlError::caddy_reload_failed(format!(
                "caddy reload failed (exit {}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }
}

/// In-memory mock `CaddyCli` for cross-platform unit tests.
#[derive(Debug, Default)]
pub struct MockCaddyCli {
    validate_calls: Mutex<Vec<String>>,
    reload_calls: Mutex<usize>,
    validate_failures_left: Mutex<usize>,
    reload_failures_left: Mutex<usize>,
}

impl MockCaddyCli {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the next `times` validation calls fail.
    pub fn fail_next_validations(&self, times: usize) {
        *self.validate_failures_left.lock().unwrap() = times;
    }

    /// Make the next `times` reload calls fail.
    pub fn fail_next_reloads(&self, times: usize) {
        *self.reload_failures_left.lock().unwrap() = times;
    }

    pub fn validate_calls(&self) -> Vec<String> {
        self.validate_calls.lock().unwrap().clone()
    }

    pub fn reload_call_count(&self) -> usize {
        *self.reload_calls.lock().unwrap()
    }
}

#[async_trait]
impl CaddyCli for MockCaddyCli {
    async fn validate(&self, config_path: &str) -> Result<()> {
        self.validate_calls
            .lock()
            .unwrap()
            .push(config_path.to_string());
        let mut remaining = self.validate_failures_left.lock().unwrap();
        if *remaining > 0 {
            *remaining -= 1;
            return Err(HostctlError::caddy_reload_failed(
                "mock caddy validate failure".to_string(),
            ));
        }
        Ok(())
    }

    async fn reload(&self) -> Result<()> {
        *self.reload_calls.lock().unwrap() += 1;
        let mut remaining = self.reload_failures_left.lock().unwrap();
        if *remaining > 0 {
            *remaining -= 1;
            return Err(HostctlError::caddy_reload_failed(
                "mock caddy reload failure".to_string(),
            ));
        }
        Ok(())
    }
}
