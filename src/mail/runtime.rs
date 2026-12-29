//! Subprocess adapter for mail server lifecycle operations (CONST-10).

use std::sync::Mutex;

use crate::core::errors::{HostctlError, Result};
use crate::runtime::{run_systemctl_user, Runtime};

/// Side-effecting operations needed by `hostctl mail install`.
pub trait MailRuntime: Send + Sync {
    /// Pull the mail server image via the configured OCI runtime.
    fn pull_image(&self, image: &str) -> Result<()>;

    /// Reload the user systemd manager after writing unit files.
    fn daemon_reload(&self) -> Result<()>;

    /// Start a user unit (`systemctl --user start <unit>`).
    fn start_unit(&self, unit: &str) -> Result<()>;
}

/// Real adapter backed by the configured OCI runtime and `systemctl --user`.
#[derive(Debug, Clone)]
pub struct RealMailRuntime {
    runtime: Runtime,
}

impl RealMailRuntime {
    pub fn new(runtime: Runtime) -> Self {
        Self { runtime }
    }

    pub fn podman() -> Self {
        Self::new(Runtime::podman())
    }
}

impl MailRuntime for RealMailRuntime {
    fn pull_image(&self, image: &str) -> Result<()> {
        let status = std::process::Command::new(self.runtime.binary())
            .args(["pull", image])
            .status()
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run {} pull: {}",
                    self.runtime.binary(),
                    e
                ))
            })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} pull failed (exit {})",
                self.runtime.binary(),
                status
            )));
        }
        Ok(())
    }

    fn daemon_reload(&self) -> Result<()> {
        run_systemctl_user(&["daemon-reload"])
    }

    fn start_unit(&self, unit: &str) -> Result<()> {
        run_systemctl_user(&["start", unit])
    }
}

/// Deterministic in-memory runtime for cross-platform unit tests.
#[derive(Debug, Default)]
pub struct MockMailRuntime {
    pub pull_calls: Mutex<Vec<String>>,
    pub daemon_reload_calls: Mutex<usize>,
    pub start_calls: Mutex<Vec<String>>,
}

impl MailRuntime for MockMailRuntime {
    fn pull_image(&self, image: &str) -> Result<()> {
        self.pull_calls.lock().unwrap().push(image.to_string());
        Ok(())
    }

    fn daemon_reload(&self) -> Result<()> {
        *self.daemon_reload_calls.lock().unwrap() += 1;
        Ok(())
    }

    fn start_unit(&self, unit: &str) -> Result<()> {
        self.start_calls.lock().unwrap().push(unit.to_string());
        Ok(())
    }
}
