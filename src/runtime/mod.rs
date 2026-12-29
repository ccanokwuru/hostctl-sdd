//! Runtime module - Phase 2+
//!
//! Defines the OCI runtime backend abstraction (`RuntimeKind`/`Runtime`), the
//! `ContainerRuntimeCli` and `SystemdUserCli` async traits using argument arrays
//! (`CONST-10`), plus real CLI adapters (Podman and Docker) and in-memory mock
//! adapters for unit tests. Real implementations invoke the configured runtime
//! binary or `systemctl --user` directly; mock implementations return
//! deterministic in-memory state for cross-platform testing.

use std::collections::HashMap;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};

/// Supported OCI-compatible container runtime backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    /// Rootless Podman (default).
    Podman,
    /// Rootless Docker.
    Docker,
}

impl Default for RuntimeKind {
    fn default() -> Self {
        Self::Podman
    }
}

impl RuntimeKind {
    /// Canonical lowercase name used in manifests and logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Podman => "podman",
            Self::Docker => "docker",
        }
    }

    /// Default CLI binary name for this runtime.
    pub fn default_binary(&self) -> &'static str {
        self.as_str()
    }
}

/// Runtime section of `@config/host.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeConfig {
    /// Selected OCI runtime backend.
    #[serde(default)]
    pub kind: RuntimeKind,

    /// Optional CLI binary override (e.g. an absolute path).
    #[serde(default)]
    pub binary: Option<String>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            kind: RuntimeKind::default(),
            binary: None,
        }
    }
}

impl RuntimeConfig {
    /// Resolve the configured backend into a concrete runtime descriptor.
    pub fn resolve(&self) -> Runtime {
        Runtime {
            kind: self.kind,
            binary: self
                .binary
                .clone()
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| self.kind.default_binary().to_string()),
        }
    }
}

/// Resolved runtime descriptor used by renderers and CLI adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub kind: RuntimeKind,
    pub binary: String,
}

impl Runtime {
    pub fn new(kind: RuntimeKind) -> Self {
        Self {
            kind,
            binary: kind.default_binary().to_string(),
        }
    }

    pub fn podman() -> Self {
        Self::new(RuntimeKind::Podman)
    }

    pub fn docker() -> Self {
        Self::new(RuntimeKind::Docker)
    }

    /// The CLI binary to invoke (e.g. `podman` or `docker`).
    pub fn binary(&self) -> &str {
        &self.binary
    }

    /// Whether this backend is Docker (affects the rootless socket env).
    pub fn is_docker(&self) -> bool {
        self.kind == RuntimeKind::Docker
    }
}

/// Environment variables required for host-side CLI invocations of the
/// configured runtime (for rootless Docker: `DOCKER_HOST` pointing at the
/// user's socket when not already set by the caller).
pub fn runtime_env_vars(runtime: &Runtime) -> Vec<(String, String)> {
    if !runtime.is_docker() || std::env::var_os("DOCKER_HOST").is_some() {
        return Vec::new();
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => vec![(
            "DOCKER_HOST".to_string(),
            format!("unix://{}/docker.sock", std::path::Path::new(&dir).display()),
        )],
        _ => Vec::new(),
    }
}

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
///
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
///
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

/// Real `ContainerRuntimeCli` backed by a configurable OCI runtime binary.
/// Use [`RealContainerRuntimeCli::podman`] or [`RealContainerRuntimeCli::docker`].
pub struct RealContainerRuntimeCli {
    runtime: Runtime,
}

impl RealContainerRuntimeCli {
    /// Adapter for the runtime described by `runtime`.
    pub fn new(runtime: &Runtime) -> Self {
        Self {
            runtime: runtime.clone(),
        }
    }

    /// Adapter for the default Podman binary.
    pub fn podman() -> Self {
        Self::new(&Runtime::podman())
    }

    /// Adapter for the default Docker binary.
    pub fn docker() -> Self {
        Self::new(&Runtime::docker())
    }

    /// The underlying CLI binary name.
    pub fn binary(&self) -> &str {
        self.runtime.binary()
    }

    /// Build a runtime CLI invocation with the backend environment applied
    /// (e.g. `DOCKER_HOST` for rootless Docker).
    fn command(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(self.runtime.binary());
        for (key, value) in runtime_env_vars(&self.runtime) {
            cmd.env(key, value);
        }
        cmd
    }
}

impl Default for RealContainerRuntimeCli {
    fn default() -> Self {
        Self::podman()
    }
}

#[async_trait::async_trait]
impl ContainerRuntimeCli for RealContainerRuntimeCli {
    async fn network_exists(&self, name: &str) -> Result<bool> {
        let filter = format!("name={name}");
        let output = self.command()
            .args([
                "network",
                "ls",
                "--filter",
                &filter,
                "--format",
                "json",
            ])
            .output()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run {} network ls: {}",
                    self.runtime.binary(), e
                ))
            })?;
        Ok(output.status.success() && !output.stdout.is_empty())
    }

    async fn network_create(&self, name: &str, driver: &str, internal: bool) -> Result<()> {
        let mut cmd = self.command();
        cmd.args(["network", "create", "--driver", driver]);
        if internal {
            cmd.args(["--internal"]);
        }
        cmd.arg(name);
        let status = cmd.status().await.map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to run {} network create: {}",
                self.runtime.binary(), e
            ))
        })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} network create {} failed (exit {})",
                self.runtime.binary(), name, status
            )));
        }
        Ok(())
    }

    async fn network_remove(&self, name: &str) -> Result<()> {
        let status = self.command()
            .args(["network", "rm", name])
            .status()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run {} network rm: {}",
                    self.runtime.binary(), e
                ))
            })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} network rm {} failed (exit {})",
                self.runtime.binary(), name, status
            )));
        }
        Ok(())
    }

    async fn network_list(&self) -> Result<Vec<ContainerRuntimeNetwork>> {
        let output = self.command()
            .args(["network", "ls", "--format", "json"])
            .output()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run {} network ls: {}",
                    self.runtime.binary(), e
                ))
            })?;
        if !output.status.success() {
            return Err(HostctlError::io_error(format!(
                "{} network ls failed (exit {})",
                self.runtime.binary(), output.status
            )));
        }
        let networks: Vec<RuntimeNetworkRaw> = parse_json_or_ndjson(&output.stdout);
        Ok(networks.into_iter().map(Into::into).collect())
    }

    async fn image_exists(&self, image: &str) -> Result<bool> {
        let filter = format!("reference={image}");
        let output = self.command()
            .args(["images", "--filter", &filter, "--format", "json"])
            .output()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run {} images: {}", self.runtime.binary(), e))
            })?;
        Ok(output.status.success() && !output.stdout.is_empty())
    }

    async fn image_pull(&self, image: &str) -> Result<()> {
        let status = self.command()
            .args(["pull", image])
            .status()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run {} pull: {}", self.runtime.binary(), e))
            })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} pull {} failed (exit {})",
                self.runtime.binary(), image, status
            )));
        }
        Ok(())
    }

    async fn container_inspect(&self, name: &str) -> Result<Option<ContainerInfo>> {
        let output = self.command()
            .args(["inspect", name])
            .output()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run {} inspect: {}", self.runtime.binary(), e))
            })?;
        if !output.status.success() {
            return Ok(None);
        }
        // Docker and Podman both emit an array for `inspect`; accept a bare
        // object as well for compatibility across versions.
        let info: Option<ContainerInfoRaw> = parse_single_or_first(&output.stdout);
        match info {
            Some(raw) => Ok(Some(raw.into())),
            None => Err(HostctlError::validation(format!(
                "Failed to parse {} inspect output",
                self.runtime.binary()
            ))),
        }
    }

    async fn container_health(&self, name: &str, cmd: &[String]) -> Result<HealthStatus> {
        let status = self.command()
            .args(["exec", name])
            .args(cmd)
            .status()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run {} exec: {}", self.runtime.binary(), e))
            })?;
        Ok(if status.success() {
            HealthStatus::Healthy
        } else {
            HealthStatus::Unhealthy
        })
    }

    async fn container_remove(&self, name: &str) -> Result<()> {
        let status = self.command()
            .args(["rm", "-f", name])
            .status()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run {} rm: {}", self.runtime.binary(), e))
            })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} rm {} failed (exit {})",
                self.runtime.binary(), name, status
            )));
        }
        Ok(())
    }
}

/// Build a `ContainerRuntimeCli` for the configured runtime backend.
pub fn runtime_cli(runtime: &Runtime) -> Box<dyn ContainerRuntimeCli> {
    Box::new(RealContainerRuntimeCli::new(runtime))
}

/// Parse either a JSON array or newline-delimited JSON (Docker `--format json`).
pub(crate) fn parse_json_or_ndjson<T: DeserializeOwned>(bytes: &[u8]) -> Vec<T> {
    if let Ok(items) = serde_json::from_slice::<Vec<T>>(bytes) {
        return items;
    }
    bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// Parse either a single JSON object or the first element of a JSON array.
fn parse_single_or_first<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if let Ok(items) = serde_json::from_slice::<Vec<T>>(bytes) {
        return items.into_iter().next();
    }
    serde_json::from_slice(bytes).ok()
}

/// Real `SystemdUserCli` backed by `tokio::process::Command`.
pub struct RealSystemdUserCli;

impl RealSystemdUserCli {
    pub fn new() -> Self {
        Self
    }
}

impl Default for RealSystemdUserCli {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl SystemdUserCli for RealSystemdUserCli {
    async fn daemon_reload(&self) -> Result<()> {
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl daemon-reload: {}", e))
            })?;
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
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl start: {}", e))
            })?;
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
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl stop: {}", e))
            })?;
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
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl restart: {}", e))
            })?;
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
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl is-active: {}", e))
            })?;
        Ok(output.status.success())
    }

    async fn unit_list_managed(&self) -> Result<Vec<String>> {
        let output = tokio::process::Command::new("systemctl")
            .args(["--user", "list-unit-files", "--all", "--no-pager"])
            .output()
            .await
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run systemctl list-unit-files: {}",
                    e
                ))
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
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
            .map_err(|e| {
                HostctlError::io_error(format!("Failed to run systemctl disable: {}", e))
            })?;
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
// Shared blocking / streaming helpers for systemctl and journalctl
// ============================================================================

/// Run `systemctl --user <args...>` with an explicit argument array (CONST-10).
pub fn run_systemctl_user(args: &[&str]) -> Result<()> {
    let output = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to run systemctl --user {}: {}",
                args.join(" "),
                e
            ))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(HostctlError::io_error(if stderr.is_empty() {
            format!("systemctl --user {} failed (exit {})", args.join(" "), output.status)
        } else {
            format!(
                "systemctl --user {} failed: {}",
                args.join(" "),
                stderr
            )
        }));
    }
    Ok(())
}

/// Apply a start/stop/restart action to a user systemd unit.
pub fn systemctl_user_action(action: &str, unit: &str) -> Result<()> {
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(HostctlError::validation(format!(
            "Unsupported systemd unit action: {}",
            action
        )));
    }
    run_systemctl_user(&[action, unit])
}

/// Return the textual `systemctl --user is-active` status for a unit.
pub fn systemd_unit_status(unit: &str) -> String {
    match std::process::Command::new("systemctl")
        .args(["--user", "is-active", unit])
        .output()
    {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if text.is_empty() {
                if output.status.success() {
                    "active".to_string()
                } else {
                    "inactive".to_string()
                }
            } else {
                text
            }
        }
        Err(_) => "unknown".to_string(),
    }
}

/// Build a `journalctl --user -u <unit> -f -n <lines> -o cat` command.
pub fn journalctl_follow_command(unit: &str, lines: usize) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("journalctl");
    cmd.args([
        "--user",
        "-u",
        unit,
        "-f",
        "-n",
        &lines.to_string(),
        "-o",
        "cat",
    ]);
    cmd
}

// ============================================================================
// Mock implementations for unit tests (cross-platform, no runtime/systemd needed)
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
    /// When true, `image_pull` fails with an I/O error (deploy tests).
    pub fail_image_pull: std::sync::Mutex<bool>,
    /// Optional queued health results; when empty `container_health` returns
    /// `Healthy`. Each call pops one result from the front (deploy tests).
    pub health_results: std::sync::Mutex<std::collections::VecDeque<HealthStatus>>,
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

    /// Make subsequent `image_pull` calls fail.
    pub fn set_fail_image_pull(&self, fail: bool) {
        *self.fail_image_pull.lock().unwrap() = fail;
    }

    /// Queue health-check results returned by `container_health`.
    pub fn push_health_results(&self, results: impl IntoIterator<Item = HealthStatus>) {
        let mut queue = self.health_results.lock().unwrap();
        queue.clear();
        queue.extend(results);
    }
}

#[async_trait::async_trait]
impl ContainerRuntimeCli for MockContainerRuntimeCli {
    async fn network_exists(&self, name: &str) -> Result<bool> {
        Ok(self.networks.lock().unwrap().contains_key(name))
    }

    async fn network_create(&self, name: &str, driver: &str, internal: bool) -> Result<()> {
        self.network_create_calls
            .lock()
            .unwrap()
            .push((name.to_string(), driver.to_string(), internal));
        self.networks.lock().unwrap().insert(
            name.to_string(),
            ContainerRuntimeNetwork {
                name: name.to_string(),
                driver: driver.to_string(),
                internal,
            },
        );
        Ok(())
    }

    async fn network_remove(&self, name: &str) -> Result<()> {
        self.network_remove_calls
            .lock()
            .unwrap()
            .push(name.to_string());
        self.networks.lock().unwrap().remove(name);
        Ok(())
    }

    async fn network_list(&self) -> Result<Vec<ContainerRuntimeNetwork>> {
        Ok(self.networks.lock().unwrap().values().cloned().collect())
    }

    async fn image_exists(&self, image: &str) -> Result<bool> {
        Ok(self
            .images
            .lock()
            .unwrap()
            .get(image)
            .copied()
            .unwrap_or(false))
    }

    async fn image_pull(&self, image: &str) -> Result<()> {
        if *self.fail_image_pull.lock().unwrap() {
            return Err(HostctlError::io_error(format!(
                "simulated image pull failure for {}",
                image
            )));
        }
        self.image_pull_calls
            .lock()
            .unwrap()
            .push(image.to_string());
        self.images.lock().unwrap().insert(image.to_string(), true);
        Ok(())
    }

    async fn container_inspect(&self, name: &str) -> Result<Option<ContainerInfo>> {
        Ok(self.containers.lock().unwrap().get(name).cloned())
    }

    async fn container_health(&self, _name: &str, cmd: &[String]) -> Result<HealthStatus> {
        self.exec_calls
            .lock()
            .unwrap()
            .push((_name.to_string(), cmd.to_vec()));
        Ok(self
            .health_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(HealthStatus::Healthy))
    }

    async fn container_remove(&self, name: &str) -> Result<()> {
        self.container_remove_calls
            .lock()
            .unwrap()
            .push(name.to_string());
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
    /// Number of upcoming `unit_restart` calls that should fail.
    pub fail_next_restarts: std::sync::Mutex<usize>,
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
        assert!(
            calls.iter().any(|u| u == unit),
            "expected systemctl start {}",
            unit
        );
    }

    pub fn assert_stop(&self, unit: &str) {
        let calls = self.stop_calls.lock().unwrap();
        assert!(
            calls.iter().any(|u| u == unit),
            "expected systemctl stop {}",
            unit
        );
    }

    pub fn assert_restart(&self, unit: &str) {
        let calls = self.restart_calls.lock().unwrap();
        assert!(
            calls.iter().any(|u| u == unit),
            "expected systemctl restart {}",
            unit
        );
    }

    /// Make the next `count` `unit_restart` calls fail.
    pub fn set_fail_next_restarts(&self, count: usize) {
        *self.fail_next_restarts.lock().unwrap() = count;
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
        let fail = {
            let mut remaining = self.fail_next_restarts.lock().unwrap();
            if *remaining > 0 {
                *remaining -= 1;
                true
            } else {
                false
            }
        };
        if fail {
            return Err(HostctlError::io_error(format!(
                "simulated systemctl restart failure for {}",
                unit
            )));
        }
        self.restart_calls.lock().unwrap().push(unit.to_string());
        self.units.lock().unwrap().insert(unit.to_string(), true);
        Ok(())
    }

    async fn unit_is_active(&self, unit: &str) -> Result<bool> {
        Ok(self.units.lock().unwrap().get(unit).copied().unwrap_or(false))
    }

    async fn unit_list_managed(&self) -> Result<Vec<String>> {
        Ok(self
            .units
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .filter(|k| k.starts_with("hostctl-"))
            .collect())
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
    pub fn new(
        container_runtime: Box<dyn ContainerRuntimeCli>,
        systemd: Box<dyn SystemdUserCli>,
    ) -> Self {
        Self {
            container_runtime,
            systemd,
        }
    }
}

// === Raw JSON types for deserialization from CLI output ===

/// Raw JSON representation from `podman network ls --format json` or
/// `docker network ls --format json` (Docker emits newline-delimited JSON and
/// represents `Internal` as a string).
#[derive(Deserialize)]
#[allow(dead_code)]
struct RuntimeNetworkRaw {
    #[serde(alias = "Name", alias = "name")]
    name: String,
    #[serde(default, alias = "Driver", alias = "driver")]
    driver: String,
    #[serde(
        default,
        alias = "Internal",
        alias = "internal",
        deserialize_with = "deserialize_boolish"
    )]
    internal: bool,
}

impl From<RuntimeNetworkRaw> for ContainerRuntimeNetwork {
    fn from(raw: RuntimeNetworkRaw) -> Self {
        Self {
            name: raw.name,
            driver: raw.driver,
            internal: raw.internal,
        }
    }
}

/// Deserialize a boolean that may be encoded as a bool or as the strings
/// `"true"`/`"false"` (Docker's `--format json`).
fn deserialize_boolish<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Boolish {
        Bool(bool),
        Str(String),
    }

    Ok(match Boolish::deserialize(deserializer)? {
        Boolish::Bool(value) => value,
        Boolish::Str(value) => value == "true" || value == "1",
    })
}

/// Raw JSON representation from `podman inspect --format json` or
/// `docker inspect --format json`.
#[derive(Deserialize)]
#[allow(dead_code)]
struct ContainerInfoRaw {
    #[serde(alias = "Name", alias = "name")]
    name: String,
    #[serde(alias = "Image", alias = "image")]
    image: String,
    #[serde(alias = "State", alias = "state")]
    state: ContainerStateRaw,
    #[serde(default, alias = "Health", alias = "health")]
    health: Option<HealthRaw>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ContainerStateRaw {
    #[serde(alias = "Status", alias = "status")]
    status: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct HealthRaw {
    #[serde(alias = "Status", alias = "status")]
    status: String,
}

impl From<ContainerInfoRaw> for ContainerInfo {
    fn from(raw: ContainerInfoRaw) -> Self {
        let state = match raw.state.status.as_str() {
            "running" => ContainerState::Running,
            "exited" => ContainerState::Exited,
            "paused" => ContainerState::Paused,
            "dead" => ContainerState::Dead,
            _ => ContainerState::Unknown,
        };
        let health = raw.health.map(|h| match h.status.as_str() {
            "healthy" => HealthStatus::Healthy,
            "unhealthy" => HealthStatus::Unhealthy,
            "starting" => HealthStatus::Starting,
            _ => HealthStatus::None,
        });
        Self {
            name: raw.name,
            image: raw.image,
            state,
            health,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runtime_kind_serde_and_binary() {
        assert_eq!(RuntimeKind::default(), RuntimeKind::Podman);
        assert_eq!(RuntimeKind::Podman.as_str(), "podman");
        assert_eq!(RuntimeKind::Docker.default_binary(), "docker");
        assert_eq!(Runtime::podman().binary(), "podman");
        assert!(!Runtime::podman().is_docker());
        assert_eq!(Runtime::docker().binary(), "docker");
        assert!(Runtime::docker().is_docker());
    }

    #[test]
    fn test_runtime_config_resolve_with_override() {
        let cfg = RuntimeConfig {
            kind: RuntimeKind::Docker,
            binary: Some("/usr/bin/podman".to_string()),
        };
        let runtime = cfg.resolve();
        assert_eq!(runtime.kind, RuntimeKind::Docker);
        assert_eq!(runtime.binary(), "/usr/bin/podman");
        assert!(runtime.is_docker());
    }

    #[test]
    fn test_parse_json_or_ndjson_handles_array_and_lines() {
        let array = br#"[{"name":"a","driver":"bridge","internal":false}]"#;
        let ndjson = b"{\"name\":\"a\",\"Driver\":\"bridge\",\"Internal\":\"false\"}\n{\"name\":\"b\",\"driver\":\"bridge\",\"internal\":\"true\"}\n";
        let from_array: Vec<RuntimeNetworkRaw> = parse_json_or_ndjson(array);
        assert_eq!(from_array.len(), 1);
        assert_eq!(from_array[0].name, "a");
        let from_lines: Vec<RuntimeNetworkRaw> = parse_json_or_ndjson(ndjson);
        assert_eq!(from_lines.len(), 2);
        assert!(!from_lines[0].internal);
        assert!(from_lines[1].internal);
    }

    #[test]
    fn test_real_cli_uses_configured_binary() {
        assert_eq!(RealContainerRuntimeCli::podman().binary(), "podman");
        assert_eq!(RealContainerRuntimeCli::docker().binary(), "docker");
        let custom = RealContainerRuntimeCli::new(&Runtime {
            kind: RuntimeKind::Docker,
            binary: "/usr/local/bin/docker".to_string(),
        });
        assert_eq!(custom.binary(), "/usr/local/bin/docker");
    }

    #[test]
    fn test_systemctl_user_action_rejects_unknown_action() {
        assert!(systemctl_user_action("disable", "hostctl-svc-api.service").is_err());
        assert!(systemctl_user_action("; rm -rf /", "x").is_err());
    }
}
