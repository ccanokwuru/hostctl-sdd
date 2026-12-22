//! Runtime module - Phase 2+
//!
//! Defines `ContainerRuntimeCli` and `SystemdUserCli` async traits using argument arrays
//! (`CONST-10`) plus real CLI adapters and in-memory mock adapters for unit tests.
//! Real implementations invoke `podman`/`docker` or `systemctl --user` directly;
//! mock implementations return deterministic in-memory state for cross-platform testing.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::core::errors::{HostctlError, Result};
use serde::Deserialize;

/// Information about a container runtime network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRuntimeNetwork {
    pub name: String,
    pub driver: String,
    pub internal: bool,
}

/// Information about a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    pub state: ContainerState,
    pub health: Option<HealthStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerState {
    Running,
    Exited,
    Paused,
    Dead,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthStatus {
    Healthy,
    Unhealthy,
    Starting,
    None,
}

/// Async trait for invoking a container runtime CLI.
///\n
/// All subprocess calls use explicit argument arrays (`Command::args`) per
/// `CONST-10`; never `sh -c` or shell interpolation. Supports Podman, Docker,
/// and other OCI-compliant runtimes.
#[async_trait::async_trait]
pub trait ContainerRuntimeCli: Send + Sync {
    /// Check whether a network exists.
    async fn network_exists(&self, name: &str) -> Result<bool>;

    /// Create a network.
    async fn network_create(&self, name: &str, driver: &str, internal: bool) -> Result<()>;

    /// Remove a network. Fails if the network is in use.
    async fn network_remove(&self, name: &str) -> Result<()>;

    /// List all networks matching an optional name filter.
    async fn network_list(&self) -> Result<Vec<ContainerRuntimeNetwork>>;

    /// Check whether a container image is present locally.
    async fn image_exists(&self, image: &str) -> Result<bool>;

    /// Pull a container image. Abort before touching systemd if pull fails.
    async fn image_pull(&self, image: &str) -> Result<()>;

    /// Inspect a running container by name. Returns `None` if absent.
    async fn container_inspect(&self, name: &str) -> Result<Option<ContainerInfo>>;

    /// Run a one-shot health-check command inside a container.
    async fn container_health(&self, name: &str, cmd: &[String]) -> Result<HealthStatus>;

    /// Remove a container by name.
    async fn container_remove(&self, name: &str) -> Result<()>;
}

/// Async trait for invoking the `systemctl --user` CLI.
///\n
/// All subprocess calls use explicit argument arrays per `CONST-10`.
#[async_trait::async_trait]
pub trait SystemdUserCli: Send + Sync {
    /// Reload user systemd manager configuration.
    async fn daemon_reload(&self) -> Result<()>;

    /// Start a user unit.
    async fn unit_start(&self, unit: &str) -> Result<()>;

    /// Stop a user unit.
    async fn unit_stop(&self, unit: &str) -> Result<()>;

    /// Restart a user unit.
    async fn unit_restart(&self, unit: &str) -> Result<()>;

    /// Check whether a unit is active (running).
    async fn unit_is_active(&self, unit: &str) -> Result<bool>;

    /// List unit files whose name starts with `hostctl-`.
    async fn unit_list_managed(&self) -> Result<Vec<String>>;

    /// Disable (remove symlinks for) a user unit.
    async fn unit_disable(&self, unit: &str) -> Result<()>;
}

/// Real `ContainerRuntimeCli` backed by `podman` CLI.
/// Can be swapped for `RealDockerCli` for Docker compatibility.
pub struct RealContainerRuntimeCli;

impl RealContainerRuntimeCli {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl ContainerRuntimeCli for RealContainerRuntimeCli {
    async fn network_exists(&self, name: &str) -> Result<bool> {
        let output = tokio::process::Command::new("podman")
            .args(["network", "ls", "--filter", format!("name={name}").as_str(), "--format", "json"])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman network ls: {}", e)))?;
        Ok(output.status.success() && !output.stdout.is_empty())
    }

    async fn network_create(&self, name: &str, driver: &str, internal: bool) -> Result<()> {
        let mut cmd = tokio::process::Command::new("podman");
        cmd.args(["network", "create", "--driver", driver]);
        if internal {
            cmd.args(["--internal"]);
        }
        cmd.arg(name);
        let status = cmd
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman network create: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "podman network create {} failed (exit {})",
                name, status
            )));
        }
        Ok(())
    }

    async fn network_remove(&self, name: &str) -> Result<()> {
        let status = tokio::process::Command::new("podman")
            .args(["network", "rm", name])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman network rm: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "podman network rm {} failed (exit {})",
                name, status
            )));
        }
        Ok(())
    }

    async fn network_list(&self) -> Result<Vec<ContainerRuntimeNetwork>> {
        let output = tokio::process::Command::new("podman")
            .args(["network", "ls", "--format", "json"])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman network ls: {}", e)))?;
        if !output.status.success() {
            return Err(HostctlError::io_error(format!(
                "podman network ls failed (exit {})",
                output.status
            )));
        }
        let networks: Vec<PodmanNetworkRaw> =
            serde_json::from_slice(&output.stdout).unwrap_or_default();
        Ok(networks.into_iter().map(|n| ContainerRuntimeNetwork {
            name: n.Name,
            driver: n.Driver,
            internal: n.Internal,
        }).collect())
    }

    async fn image_exists(&self, image: &str) -> Result<bool> {
        let output = tokio::process::Command::new("podman")
            .args(["images", "--filter", format!("reference={image}").as_str(), "--format", "json"])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman images: {}", e)))?;
        Ok(output.status.success() && !output.stdout.is_empty())
    }

    async fn image_pull(&self, image: &str) -> Result<()> {
        let status = tokio::process::Command::new("podman")
            .args(["pull", image])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman pull: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "podman pull {} failed (exit {})",
                image, status
            )));
        }
        Ok(())
    }

    async fn container_inspect(&self, name: &str) -> Result<Option<ContainerInfo>> {
        let output = tokio::process::Command::new("podman")
            .args(["inspect", "--format", "json", name])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman inspect: {}", e)))?;
        if !output.status.success() {
            return Ok(None);
        }
        let info: ContainerInfoRaw =
            serde_json::from_slice(&output.stdout).map_err(|e| HostctlError::json_error(e))?;
        Ok(Some(info.into()))
    }

    async fn container_health(&self, name: &str, cmd: &[String]) -> Result<HealthStatus> {
        let status = tokio::process::Command::new("podman")
            .args(["exec", name])
            .args(cmd)
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman exec: {}", e)))?;
        Ok(if status.success() { HealthStatus::Healthy } else { HealthStatus::Unhealthy })
    }

    async fn container_remove(&self, name: &str) -> Result<()> {
        let status = tokio::process::Command::new("podman")
            .args(["rm", "-f", name])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run podman rm: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "podman rm {} failed (exit {})",
                name, status
            )));
        }
        Ok(())
    }
}

/// Real `SystemdUserCli` backed by `tokio::process::Command`.
pub struct RealSystemdUserCli;

impl RealSystemdUserCli {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl SystemdUserCli for RealSystemdUserCli {
    async fn daemon_reload(&self) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl daemon-reload: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "systemctl --user daemon-reload failed (exit {})",
                status
            )));
        }
        Ok(())
    }

    async fn unit_start(&self, unit: &str) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "start", unit])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl start: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "systemctl --user start {} failed (exit {})",
                unit, status
            )));
        }
        Ok(())
    }

    async fn unit_stop(&self, unit: &str) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "stop", unit])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl stop: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "systemctl --user stop {} failed (exit {})",
                unit, status
            )));
        }
        Ok(())
    }

    async fn unit_restart(&self, unit: &str) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "restart", unit])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl restart: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "systemctl --user restart {} failed (exit {})",
                unit, status
            )));
        }
        Ok(())
    }

    async fn unit_is_active(&self, unit: &str) -> Result<bool> {
        let output = tokio::process::Command::new("systemctl")
            .args(["--user", "is-active", unit])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl is-active: {}", e)))?;
        Ok(output.status.success())
    }

    async fn unit_list_managed(&self) -> Result<Vec<String>> {
        let output = tokio::process::Command::new("systemctl")
            .args(["--user", "list-unit-files", "--all", "--no-pager"])
            .output()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl list-unit-files: {}", e)))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines()
            .filter(|l| l.starts_with("hostctl-"))
            .map(|l| l.split_whitespace().next().unwrap_or("").to_string())
            .filter(|s| !s.is_empty())
            .collect())
    }

    async fn unit_disable(&self, unit: &str) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "disable", unit])
            .status()
            .await
            .map_err(|e| HostctlError::io_error(format!("Failed to run systemctl disable: {}", e)))?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "systemctl --user disable {} failed (exit {})",
                unit, status
            )));
        }
        Ok(())
    }
}

// ============================================================================
// Mock implementations for unit tests (cross-platform, no Podman/systemd needed)
// ============================================================================

/// In-memory mock `ContainerRuntimeCli`. Callers pre-populate state and assert call counts.
#[derive(Debug, Default)]
pub struct MockContainerRuntimeCli {
    pub networks: std::sync::Mutex<HashMap<String, ContainerRuntimeNetwork>>,
    pub images: std::sync::Mutex<HashMap<String, bool>>,
    pub containers: std::sync::Mutex<HashMap<String, ContainerInfo>>,
    pub network_create_calls: std::sync::Mutex<Vec<(String, String, bool)>>,
    pub network_remove_calls: std::sync::Mutex<Vec<String>>,
    pub image_pull_calls: std::sync::Mutex<Vec<String>>,
    pub container_remove_calls: std::sync::Mutex<Vec<String>>,
    pub exec_calls: std::sync::Mutex<Vec<(String, Vec<String>)>>,
}

impl MockContainerRuntimeCli {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that a network create was invoked.
    pub fn assert_network_create(&self, name: &str) {
        let calls = self.network_create_calls.lock().unwrap();
        assert!(
            calls.iter().any(|(n, _, _)| n == name),
            "expected container runtime network create for '{}', calls: {:?}",
            name, *calls
        );
    }

    /// Record that a network rm was invoked.
    pub fn assert_network_remove(&self, name: &str) {
        let calls = self.network_remove_calls.lock().unwrap();
        assert!(
            calls.iter().any(|n| n == name),
            "expected container runtime network rm for '{}', calls: {:?}",
            name, *calls
        );
    }
}

#[async_trait::async_trait]
impl ContainerRuntimeCli for MockContainerRuntimeCli {
    async fn network_exists(&self, name: &str) -> Result<bool> {
        Ok(self.networks.lock().unwrap().contains_key(name))
    }

    async fn network_create(&self, name: &str, driver: &str, internal: bool) -> Result<()> {
        self.network_create_calls.lock().unwrap().push((name.to_string(), driver.to_string(), internal));
        self.networks.lock().unwrap().insert(name.to_string(), ContainerRuntimeNetwork {
            name: name.to_string(),
            driver: driver.to_string(),
            internal,
        });
        Ok(())
    }

    async fn network_remove(&self, name: &str) -> Result<()> {
        self.network_remove_calls.lock().unwrap().push(name.to_string());
        self.networks.lock().unwrap().remove(name);
        Ok(())
    }

    async fn network_list(&self) -> Result<Vec<ContainerRuntimeNetwork>> {
        Ok(self.networks.lock().unwrap().values().cloned().collect())
    }

    async fn image_exists(&self, image: &str) -> Result<bool> {
        Ok(self.images.lock().unwrap().get(image).copied().unwrap_or(false))
    }

    async fn image_pull(&self, image: &str) -> Result<()> {
        self.image_pull_calls.lock().unwrap().push(image.to_string());
        self.images.lock().unwrap().insert(image.to_string(), true);
        Ok(())
    }

    async fn container_inspect(&self, name: &str) -> Result<Option<ContainerInfo>> {
        Ok(self.containers.lock().unwrap().get(name).cloned())
    }

    async fn container_health(&self, _name: &str, _cmd: &[String]) -> Result<HealthStatus> {
        Ok(HealthStatus::Healthy)
    }

    async fn container_remove(&self, name: &str) -> Result<()> {
        self.container_remove_calls.lock().unwrap().push(name.to_string());
        self.containers.lock().unwrap().remove(name);
        Ok(())
    }
}

/// In-memory mock `SystemdUserCli`.
#[derive(Debug, Default)]
pub struct MockSystemdUserCli {
    pub units: std::sync::Mutex<HashMap<String, bool>>, // name -> is_active
    pub start_calls: std::sync::Mutex<Vec<String>>,
    pub stop_calls: std::sync::Mutex<Vec<String>>,
    pub restart_calls: std::sync::Mutex<Vec<String>>,
    pub disable_calls: std::sync::Mutex<Vec<String>>,
    pub daemon_reload_calls: std::sync::Mutex<usize>,
}

impl MockSystemdUserCli {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_active(&self, unit: &str, active: bool) {
        self.units.lock().unwrap().insert(unit.to_string(), active);
    }

    pub fn assert_start(&self, unit: &str) {
        let calls = self.start_calls.lock().unwrap();
        assert!(calls.iter().any(|u| u == unit), "expected systemctl start {}", unit);
    }

    pub fn assert_stop(&self, unit: &str) {
        let calls = self.stop_calls.lock().unwrap();
        assert!(calls.iter().any(|u| u == unit), "expected systemctl stop {}", unit);
    }

    pub fn assert_restart(&self, unit: &str) {
        let calls = self.restart_calls.lock().unwrap();
        assert!(calls.iter().any(|u| u == unit), "expected systemctl restart {}", unit);
    }
}

#[async_trait::async_trait]
impl SystemdUserCli for MockSystemdUserCli {
    async fn daemon_reload(&self) -> Result<()> {
        *self.daemon_reload_calls.lock().unwrap() += 1;
        Ok(())
    }

    async fn unit_start(&self, unit: &str) -> Result<()> {
        self.start_calls.lock().unwrap().push(unit.to_string());
        self.units.lock().unwrap().insert(unit.to_string(), true);
        Ok(())
    }

    async fn unit_stop(&self, unit: &str) -> Result<()> {
        self.stop_calls.lock().unwrap().push(unit.to_string());
        self.units.lock().unwrap().insert(unit.to_string(), false);
        Ok(())
    }

    async fn unit_restart(&self, unit: &str) -> Result<()> {
        self.restart_calls.lock().unwrap().push(unit.to_string());
        self.units.lock().unwrap().insert(unit.to_string(), true);
        Ok(())
    }

    async fn unit_is_active(&self, unit: &str) -> Result<bool> {
        Ok(self.units.lock().unwrap().get(unit).copied().unwrap_or(false))
    }

    async fn unit_list_managed(&self) -> Result<Vec<String>> {
        Ok(self.units.lock().unwrap().keys().cloned().filter(|k| k.starts_with("hostctl-")).collect())
    }

    async fn unit_disable(&self, unit: &str) -> Result<()> {
        self.disable_calls.lock().unwrap().push(unit.to_string());
        self.units.lock().unwrap().remove(unit);
        Ok(())
    }
}

/// Runtime service container combining both CLI adapters.
pub struct RuntimeServices {
    pub container_runtime: Box<dyn ContainerRuntimeCli>,
    pub systemd: Box<dyn SystemdUserCli>,
}

impl RuntimeServices {
    pub fn new(container_runtime: Box<dyn ContainerRuntimeCli>, systemd: Box<dyn SystemdUserCli>) -> Self {
        Self { container_runtime, systemd }
    }
}

// === Raw JSON types for deserialization from CLI output ===

/// Raw JSON representation from `podman network ls --format json`.
#[derive(Deserialize)]
#[allow(dead_code)]
struct PodmanNetworkRaw {
    Name: String,
    Driver: String,
    Internal: bool,
}

/// Raw JSON representation from `podman inspect --format json`.
#[derive(Deserialize)]
#[allow(dead_code)]
struct ContainerInfoRaw {
    Name: String,
    Image: String,
    State: ContainerStateRaw,
    Health: Option<HealthRaw>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ContainerStateRaw {
    Status: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct HealthRaw {
    Status: String,
}

impl From<ContainerInfoRaw> for ContainerInfo {
    fn from(raw: ContainerInfoRaw) -> Self {
        let state = match raw.State.Status.as_str() {
            "running" => ContainerState::Running,
            "exited" => ContainerState::Exited,
            "paused" => ContainerState::Paused,
            "dead" => ContainerState::Dead,
            _ => ContainerState::Unknown,
        };
        let health = raw.Health.map(|h| match h.Status.as_str() {
            "healthy" => HealthStatus::Healthy,
            "unhealthy" => HealthStatus::Unhealthy,
            "starting" => HealthStatus::Starting,
            _ => HealthStatus::None,
        });
        Self {
            name: raw.Name,
            image: raw.Image,
            state,
            health,
        }
    }
}