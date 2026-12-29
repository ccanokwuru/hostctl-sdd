//! Service image deployment, release history, health verification and
//! automatic rollback (SPEC-03.R4/R5, SPEC-10 channel A/B).
//!
//! All external mutations are performed through the [`ContainerRuntimeCli`] and
//! [`SystemdUserCli`] traits so the orchestration is unit-testable without a
//! container runtime or systemd (Tier 1 tests).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, remove_file_if_exists, write_atomic};
use crate::manifest::{validate_name, WebServiceManifest};
use crate::runtime::{
    ContainerRuntimeCli, HealthStatus, SystemdUserCli,
};
use crate::units::renderer::render_service_service_unit;

const SERVICE_PREFIX: &str = "hostctl-svc-";

/// One deployed service image record stored in `releases.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRelease {
    pub tag_or_digest: String,
    pub deployed_at: String,
    pub status: String,
}

/// On-disk shape of `@web-services/<name>/releases.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceReleasesFile {
    #[serde(default)]
    pub releases: Vec<ServiceRelease>,
}

/// Result summary of a service deploy.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDeployResult {
    pub app: String,
    pub release: String,
    pub tag: String,
    pub image: String,
    pub previous: Option<String>,
    pub unit: String,
    pub healthy: bool,
    pub dry_run: bool,
}

/// Result summary of a manual service rollback.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRollbackResult {
    pub app: String,
    pub release: String,
    pub image: String,
    pub previous: Option<String>,
    pub current: String,
    pub unit: String,
    pub dry_run: bool,
}

/// Timing controls for tests (production uses manifest health timeout).
#[derive(Debug, Clone)]
pub struct ServiceDeployTiming {
    pub poll_interval: Duration,
    pub timeout_override: Option<Duration>,
    pub now: Option<DateTime<Utc>>,
}

impl Default for ServiceDeployTiming {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            timeout_override: None,
            now: None,
        }
    }
}

/// Service deployer / rollback manager.
pub struct ServiceDeployer;

impl ServiceDeployer {
    /// Deploy a service image tag through the real configured runtime/systemd.
    #[allow(clippy::too_many_arguments)]
    pub async fn deploy(
        root: &Path,
        app_name: &str,
        tag: Option<&str>,
        config: &HostConfig,
        runtime: &dyn ContainerRuntimeCli,
        systemd: &dyn SystemdUserCli,
        systemd_user_dir: &Path,
        dry_run: bool,
    ) -> Result<ServiceDeployResult> {
        Self::deploy_with_timing(
            root,
            app_name,
            tag,
            config,
            runtime,
            systemd,
            systemd_user_dir,
            dry_run,
            &ServiceDeployTiming::default(),
        )
        .await
    }

    /// Deploy with injectable runtime/systemd/timing (used by API + tests).
    #[allow(clippy::too_many_arguments)]
    pub async fn deploy_with_timing(
        root: &Path,
        app_name: &str,
        tag: Option<&str>,
        config: &HostConfig,
        runtime: &dyn ContainerRuntimeCli,
        systemd: &dyn SystemdUserCli,
        systemd_user_dir: &Path,
        dry_run: bool,
        timing: &ServiceDeployTiming,
    ) -> Result<ServiceDeployResult> {
        validate_name(app_name)?;
        let manifest_path = root.join("@web-services").join(app_name).join("app.json");
        let manifest = load_service_manifest(root, app_name)?;
        let original_manifest_bytes = fs::read(&manifest_path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read service manifest {}: {}",
                manifest_path.display(),
                e
            ))
        })?;

        let target_image = match tag {
            Some(raw) => resolve_image_tag(&manifest.image, raw)?,
            None => manifest.image.clone(),
        };
        let release = tag_from_image(&target_image);
        let unit_name = format!("{SERVICE_PREFIX}{app_name}.service");
        let oci_runtime = config.runtime.resolve();
        let target_manifest = WebServiceManifest {
            image: target_image.clone(),
            ..manifest.clone()
        };
        let target_unit = render_service_service_unit(
            &target_manifest,
            root,
            app_name,
            Vec::new(),
            &oci_runtime,
        );

        if dry_run {
            return Ok(ServiceDeployResult {
                app: app_name.to_string(),
                release,
                tag: release_from_ref(&target_image),
                image: target_image,
                previous: Some(manifest.image.clone()),
                unit: unit_name,
                healthy: true,
                dry_run: true,
            });
        }

        activate_image(
            root,
            app_name,
            &manifest,
            &original_manifest_bytes,
            &target_image,
            config,
            runtime,
            systemd,
            systemd_user_dir,
            timing,
            &target_unit,
        )
        .await?;

        Ok(ServiceDeployResult {
            app: app_name.to_string(),
            release,
            tag: release_from_ref(&target_image),
            image: target_image,
            previous: Some(manifest.image.clone()),
            unit: unit_name,
            healthy: true,
            dry_run: false,
        })
    }

    /// Roll back a service to the previous healthy release or an explicit
    /// target tag/image recorded in `releases.json`.
    #[allow(clippy::too_many_arguments)]
    pub async fn rollback(
        root: &Path,
        app_name: &str,
        target: Option<&str>,
        config: &HostConfig,
        runtime: &dyn ContainerRuntimeCli,
        systemd: &dyn SystemdUserCli,
        systemd_user_dir: &Path,
        dry_run: bool,
        timing: &ServiceDeployTiming,
    ) -> Result<ServiceRollbackResult> {
        validate_name(app_name)?;
        let manifest = load_service_manifest(root, app_name)?;
        let history = load_history(root, app_name)?;

        let previous_image = manifest.image.clone();
        let target_image = match target {
            Some(requested) => {
                if let Some(record) = history
                    .iter()
                    .rev()
                    .find(|r| r.tag_or_digest == requested && r.status == "healthy")
                {
                    record.tag_or_digest.clone()
                } else if validate_image_tag(requested).is_ok() {
                    resolve_image_tag(&manifest.image, requested)?
                } else {
                    return Err(HostctlError::not_found(format!(
                        "No healthy release '{}' found for service '{}'",
                        requested, app_name
                    )));
                }
            }
            None => history
                .iter()
                .rev()
                .find(|r| r.status == "healthy" && r.tag_or_digest != manifest.image)
                .map(|r| r.tag_or_digest.clone())
                .ok_or_else(|| {
                    HostctlError::not_found(format!(
                        "No previous healthy release exists for service '{}'",
                        app_name
                    ))
                })?,
        };

        if target_image == manifest.image {
            return Err(HostctlError::not_found(format!(
                "Service '{}' is already running image '{}'",
                app_name, target_image
            )));
        }

        let unit_name = format!("{SERVICE_PREFIX}{app_name}.service");
        let release = release_from_ref(&target_image);
        if dry_run {
            return Ok(ServiceRollbackResult {
                app: app_name.to_string(),
                release,
                image: target_image,
                previous: Some(previous_image),
                current: release_from_ref(&manifest.image),
                unit: unit_name,
                dry_run: true,
            });
        }

        let manifest_path = root.join("@web-services").join(app_name).join("app.json");
        let original_manifest_bytes = fs::read(&manifest_path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read service manifest {}: {}",
                manifest_path.display(),
                e
            ))
        })?;
        let oci_runtime = config.runtime.resolve();
        let target_manifest = WebServiceManifest {
            image: target_image.clone(),
            ..manifest.clone()
        };
        let target_unit = render_service_service_unit(
            &target_manifest,
            root,
            app_name,
            Vec::new(),
            &oci_runtime,
        );

        activate_image(
            root,
            app_name,
            &manifest,
            &original_manifest_bytes,
            &target_image,
            config,
            runtime,
            systemd,
            systemd_user_dir,
            timing,
            &target_unit,
        )
        .await?;

        Ok(ServiceRollbackResult {
            app: app_name.to_string(),
            release,
            image: target_image,
            previous: Some(previous_image),
            current: release_from_ref(&manifest.image),
            unit: unit_name,
            dry_run: false,
        })
    }
}

/// Validate and load `@web-services/<name>/app.json`.
pub fn validate_service_app(root: &Path, app_name: &str) -> Result<WebServiceManifest> {
    validate_name(app_name)?;
    let manifest_path = root.join("@web-services").join(app_name).join("app.json");
    if !manifest_path.is_file() {
        let static_manifest = root.join("@statics").join(app_name).join("app.json");
        if static_manifest.is_file() {
            return Err(HostctlError::Unsupported(format!(
                "App '{}' is a static app; use --from for static deployments",
                app_name
            )));
        }
        return Err(HostctlError::not_found(format!(
            "Web service '{}' not found at {}",
            app_name,
            manifest_path.display()
        )));
    }
    let content = fs::read_to_string(&manifest_path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read service manifest {}: {}",
            manifest_path.display(),
            e
        ))
    })?;
    let manifest: WebServiceManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid service manifest {}: {}",
            manifest_path.display(),
            e
        ))
    })?;
    manifest.validate_syntax()?;
    if manifest.base.name != app_name {
        return Err(HostctlError::validation(format!(
            "Service directory '{}' does not match manifest name '{}'",
            app_name, manifest.base.name
        )));
    }
    Ok(manifest)
}

fn load_service_manifest(root: &Path, app_name: &str) -> Result<WebServiceManifest> {
    validate_service_app(root, app_name)
}

/// Validate an OCI image tag supplied via `--tag` / JSON API.
pub fn validate_image_tag(tag: &str) -> Result<()> {
    if tag.is_empty() || tag.len() > 128 {
        return Err(HostctlError::validation(
            "Image tag must be 1..=128 characters".to_string(),
        ));
    }
    let mut chars = tag.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return Err(HostctlError::validation(format!(
            "Invalid image tag '{}': must match [A-Za-z0-9_][A-Za-z0-9._-]*",
            tag
        )));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return Err(HostctlError::validation(format!(
            "Invalid image tag '{}': must match [A-Za-z0-9_][A-Za-z0-9._-]*",
            tag
        )));
    }
    if tag.contains("..") {
        return Err(HostctlError::validation(format!(
            "Invalid image tag '{}': must not contain '..'",
            tag
        )));
    }
    Ok(())
}

/// Replace (or add) the tag portion of `current_image` with `tag`.
///
/// Handles registry ports (`localhost:5000/foo:old` -> `localhost:5000/foo:new`)
/// and strips any existing `@sha256:` digest before appending the new tag.
pub fn resolve_image_tag(current_image: &str, tag: &str) -> Result<String> {
    validate_image_tag(tag)?;
    let without_digest = current_image.split('@').next().unwrap_or(current_image).trim();
    if without_digest.is_empty() {
        return Err(HostctlError::validation(
            "Current service image reference is empty".to_string(),
        ));
    }
    let last_slash = without_digest.rfind('/');
    let last_colon = without_digest.rfind(':');
    let repo = match last_colon {
        Some(colon) if last_slash.map(|s| colon > s).unwrap_or(true) => &without_digest[..colon],
        _ => without_digest,
    };
    if repo.is_empty() || repo.contains(char::is_whitespace) {
        return Err(HostctlError::validation(format!(
            "Invalid current service image '{}'",
            current_image
        )));
    }
    Ok(format!("{}:{}", repo, tag))
}

/// Extract the tag portion from an image reference (without registry port).
pub fn tag_from_image(image: &str) -> String {
    let without_digest = image.split('@').next().unwrap_or(image);
    let last_slash = without_digest.rfind('/');
    let last_colon = without_digest.rfind(':');
    match last_colon {
        Some(colon) if last_slash.map(|s| colon > s).unwrap_or(true) => {
            without_digest[colon + 1..].to_string()
        }
        _ => "latest".to_string(),
    }
}

fn release_from_ref(image: &str) -> String {
    tag_from_image(image)
}

/// Path to `@web-services/<name>/releases.json`.
pub fn releases_path(root: &Path, app_name: &str) -> PathBuf {
    root.join("@web-services")
        .join(app_name)
        .join("releases.json")
}

/// Load release history records from disk.
pub fn load_history(root: &Path, app_name: &str) -> Result<Vec<ServiceRelease>> {
    let path = releases_path(root, app_name);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read release history {}: {}",
            path.display(),
            e
        ))
    })?;
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(file) = serde_json::from_str::<ServiceReleasesFile>(&content) {
        return Ok(file.releases);
    }
    // Tolerate a bare array for hand-written or early files.
    serde_json::from_str::<Vec<ServiceRelease>>(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid service release history {}: {}",
            path.display(),
            e
        ))
    })
}

fn save_history(root: &Path, app_name: &str, releases: &[ServiceRelease]) -> Result<()> {
    let path = releases_path(root, app_name);
    let file = ServiceReleasesFile {
        releases: releases.to_vec(),
    };
    let mut bytes = serde_json::to_vec_pretty(&file).map_err(HostctlError::json_error)?;
    bytes.push(b'\n');
    write_atomic(&path, &bytes)
}

fn append_release(
    root: &Path,
    app_name: &str,
    config: &HostConfig,
    record: ServiceRelease,
) -> Result<()> {
    let mut releases = load_history(root, app_name)?;
    releases.push(record);
    let retention = (config.release_retention as usize).max(1);
    if releases.len() > retention {
        let drop_count = releases.len() - retention;
        releases.drain(0..drop_count);
    }
    save_history(root, app_name, &releases)
}

#[allow(clippy::too_many_arguments)]
async fn activate_image(
    root: &Path,
    app_name: &str,
    previous_manifest: &WebServiceManifest,
    original_manifest_bytes: &[u8],
    target_image: &str,
    config: &HostConfig,
    runtime: &dyn ContainerRuntimeCli,
    systemd: &dyn SystemdUserCli,
    systemd_user_dir: &Path,
    timing: &ServiceDeployTiming,
    target_unit: &str,
) -> Result<()> {
    let unit_name = format!("{SERVICE_PREFIX}{app_name}.service");
    let manifest_path = root.join("@web-services").join(app_name).join("app.json");
    let oci_runtime = config.runtime.resolve();
    let staged_path = root.join("@units/services").join(&unit_name);
    let installed_path = systemd_user_dir.join(&unit_name);
    let now = timing.now.unwrap_or_else(Utc::now);

    // Snapshot the previous unit (or render it from the previous manifest if
    // this is the first rollout) so rollback can restore the exact prior unit.
    let previous_unit_bytes = match fs::read(&installed_path) {
        Ok(bytes) => bytes,
        Err(_) => render_service_service_unit(
            previous_manifest,
            root,
            app_name,
            Vec::new(),
            &oci_runtime,
        )
        .into_bytes(),
    };

    // SPEC-03.R5 step 1: pull before touching systemd/manifest. A failed pull
    // aborts cleanly with no mutation.
    runtime.image_pull(target_image).await?;

    let mut updated_manifest = previous_manifest.clone();
    updated_manifest.image = target_image.to_string();
    let mut manifest_bytes =
        serde_json::to_vec_pretty(&updated_manifest).map_err(HostctlError::json_error)?;
    manifest_bytes.push(b'\n');

    let activation = async {
        write_atomic(&manifest_path, &manifest_bytes)?;
        ensure_dir_default(&root.join("@units/services"))?;
        ensure_dir_default(systemd_user_dir)?;
        write_atomic(&staged_path, target_unit.as_bytes())?;
        write_atomic(&installed_path, target_unit.as_bytes())?;
        systemd.daemon_reload().await?;
        systemd.unit_restart(&unit_name).await?;
        wait_for_health(
            app_name,
            runtime,
            systemd,
            &updated_manifest,
            timing,
        )
        .await
        .map_err(HostctlError::io_error)
    }
    .await;

    match activation {
        Ok(()) => {
            let record = ServiceRelease {
                tag_or_digest: target_image.to_string(),
                deployed_at: now.to_rfc3339(),
                status: "healthy".to_string(),
            };
            append_release(root, app_name, config, record)?;
            Ok(())
        }
        Err(deploy_err) => {
            // SPEC-03.R5 step 5: restore manifest + unit, restart, re-verify.
            let rollback_result: Result<()> = async {
                write_atomic(&manifest_path, original_manifest_bytes)?;
                ensure_dir_default(&root.join("@units/services"))?;
                ensure_dir_default(systemd_user_dir)?;
                write_atomic(&staged_path, &previous_unit_bytes)?;
                write_atomic(&installed_path, &previous_unit_bytes)?;
                systemd.daemon_reload().await?;
                systemd.unit_restart(&unit_name).await?;
                wait_for_health(
                    app_name,
                    runtime,
                    systemd,
                    previous_manifest,
                    timing,
                )
                .await
                .map_err(HostctlError::io_error)
            }
            .await;

            match rollback_result {
                Ok(()) => {
                    let record = ServiceRelease {
                        tag_or_digest: target_image.to_string(),
                        deployed_at: now.to_rfc3339(),
                        status: "rolled_back".to_string(),
                    };
                    if let Err(e) = append_release(root, app_name, config, record) {
                        warn!("failed to record rolled-back release: {}", e);
                    }
                    Err(HostctlError::deploy_rolled_back(format!(
                        "Service '{}' failed to deploy '{}': {}; rolled back to '{}'",
                        app_name, target_image, deploy_err, previous_manifest.image
                    )))
                }
                Err(rollback_err) => {
                    let record = ServiceRelease {
                        tag_or_digest: target_image.to_string(),
                        deployed_at: now.to_rfc3339(),
                        status: "rollback_failed".to_string(),
                    };
                    if let Err(e) = append_release(root, app_name, config, record) {
                        warn!("failed to record rollback-failed release: {}", e);
                    }
                    Err(HostctlError::rollback_failed(format!(
                        "Service '{}' failed to deploy '{}': {}; rollback to '{}' also failed: {}",
                        app_name, target_image, deploy_err, previous_manifest.image, rollback_err
                    )))
                }
            }
        }
    }
}

async fn wait_for_health(
    app_name: &str,
    runtime: &dyn ContainerRuntimeCli,
    systemd: &dyn SystemdUserCli,
    manifest: &WebServiceManifest,
    timing: &ServiceDeployTiming,
) -> std::result::Result<(), String> {
    let unit = format!("{SERVICE_PREFIX}{app_name}.service");
    let timeout = timing.timeout_override.unwrap_or_else(|| {
        manifest
            .health
            .as_ref()
            .map(|h| Duration::from_secs(h.startup_timeout_secs as u64))
            .unwrap_or_else(|| Duration::from_secs(5))
    });
    let deadline = tokio::time::Instant::now() + timeout;

    loop {
        let active = systemd.unit_is_active(&unit).await.unwrap_or(false);
        if active {
            match &manifest.health {
                Some(health) => {
                    let container = format!("{SERVICE_PREFIX}{app_name}");
                    let url = format!(
                        "http://127.0.0.1:{}{}",
                        manifest.internal_port, health.path
                    );
                    let cmd = vec![
                        "wget".to_string(),
                        "-qO-".to_string(),
                        url,
                    ];
                    match runtime.container_health(&container, &cmd).await {
                        Ok(HealthStatus::Healthy) => return Ok(()),
                        Ok(HealthStatus::Starting) => {}
                        Ok(HealthStatus::Unhealthy) => {
                            return Err("container health check reported unhealthy".to_string())
                        }
                        Ok(HealthStatus::None) => {
                            return Err("container has no health status".to_string())
                        }
                        Err(err) => return Err(format!("health check failed: {}", err)),
                    }
                }
                None => return Ok(()),
            }
        }

        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "service '{}' did not become healthy within {:?}",
                app_name, timeout
            ));
        }
        let sleep_for = timing
            .poll_interval
            .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
        if !sleep_for.is_zero() {
            tokio::time::sleep(sleep_for).await;
        }
    }
}

/// Remove an installed/staged service unit on app removal (helper for tests
/// and future reconciliation).
pub fn remove_service_unit(
    root: &Path,
    app_name: &str,
    systemd_user_dir: &Path,
) -> Result<()> {
    let unit_name = format!("{SERVICE_PREFIX}{app_name}.service");
    remove_file_if_exists(&root.join("@units/services").join(&unit_name))?;
    remove_file_if_exists(&systemd_user_dir.join(&unit_name))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::HostConfig;
    use crate::manifest::{AppConfig, AppType, NetworkAttachment};
    use crate::runtime::{MockContainerRuntimeCli, MockSystemdUserCli};
    use tempfile::TempDir;

    fn setup(root: &Path, user_dir: &Path, image: &str) {
        let manifest = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "api".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec!["api.example.com".to_string()],
            image: image.to_string(),
            internal_port: 3000,
            protocol: "http".to_string(),
            websocket: false,
            compression: true,
            headers: Default::default(),
            networks: vec![NetworkAttachment {
                name: "public-web".to_string(),
                alias: Some("api".to_string()),
            }],
            database: None,
            health: Some(crate::manifest::HealthConfig {
                path: "/health".to_string(),
                interval_secs: 30,
                timeout_secs: 5,
                startup_timeout_secs: 90,
            }),
            resources: None,
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        };
        let dir = root.join("@web-services/api");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("app.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        fs::create_dir_all(user_dir).unwrap();
    }

    fn fast_timing() -> ServiceDeployTiming {
        ServiceDeployTiming {
            poll_interval: Duration::from_millis(5),
            timeout_override: Some(Duration::from_millis(50)),
            now: Some(Utc::now()),
        }
    }

    #[test]
    fn validate_image_tag_rejects_unsafe_values() {
        assert!(validate_image_tag("abc1234").is_ok());
        assert!(validate_image_tag("v1.2.3-rc_1").is_ok());
        assert!(validate_image_tag("").is_err());
        assert!(validate_image_tag("../escape").is_err());
        assert!(validate_image_tag("tag with space").is_err());
        assert!(validate_image_tag("a;rm -rf /").is_err());
    }

    #[test]
    fn resolve_image_tag_replaces_only_tag_and_preserves_registry_port() {
        assert_eq!(
            resolve_image_tag("ghcr.io/acme/project-api:production", "8f3a1c2").unwrap(),
            "ghcr.io/acme/project-api:8f3a1c2"
        );
        assert_eq!(
            resolve_image_tag("localhost:5000/acme/api", "v2").unwrap(),
            "localhost:5000/acme/api:v2"
        );
        assert_eq!(
            resolve_image_tag("ghcr.io/acme/api@sha256:deadbeef", "v3").unwrap(),
            "ghcr.io/acme/api:v3"
        );
        assert_eq!(tag_from_image("localhost:5000/acme/api:v2"), "v2");
        assert_eq!(tag_from_image("localhost:5000/acme/api"), "latest");
    }

    #[tokio::test]
    async fn deploy_updates_manifest_unit_and_history() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        let config = HostConfig::default();

        let result = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("8f3a1c2"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap();

        assert_eq!(result.app, "api");
        assert_eq!(result.release, "8f3a1c2");
        assert_eq!(result.image, "ghcr.io/acme/project-api:8f3a1c2");
        assert_eq!(result.previous.as_deref(), Some("ghcr.io/acme/project-api:production"));

        let manifest = validate_service_app(&root, "api").unwrap();
        assert_eq!(manifest.image, "ghcr.io/acme/project-api:8f3a1c2");

        let unit_path = user_dir.join("hostctl-svc-api.service");
        let unit = fs::read_to_string(&unit_path).unwrap();
        assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
        assert!(unit.contains("ghcr.io/acme/project-api:8f3a1c2"));
        assert!(root
            .join("@units/services/hostctl-svc-api.service")
            .is_file());

        let history = load_history(&root, "api").unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].tag_or_digest, "ghcr.io/acme/project-api:8f3a1c2");
        assert_eq!(history[0].status, "healthy");

        assert_eq!(
            runtime.image_pull_calls.lock().unwrap().as_slice(),
            &["ghcr.io/acme/project-api:8f3a1c2".to_string()]
        );
        systemd.assert_restart("hostctl-svc-api.service");
        assert!(*systemd.daemon_reload_calls.lock().unwrap() >= 1);
        let exec = runtime.exec_calls.lock().unwrap();
        assert_eq!(exec.len(), 1);
        assert_eq!(exec[0].0, "hostctl-svc-api");
        assert!(exec[0].1.contains(&"http://127.0.0.1:3000/health".to_string()));
    }

    #[tokio::test]
    async fn deploy_history_honors_release_retention() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        let mut config = HostConfig::default();
        config.release_retention = 2;

        for tag in ["v1", "v2", "v3"] {
            ServiceDeployer::deploy_with_timing(
                &root,
                "api",
                Some(tag),
                &config,
                &runtime,
                &systemd,
                &user_dir,
                false,
                &fast_timing(),
            )
            .await
            .unwrap();
        }
        let history = load_history(&root, "api").unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].tag_or_digest, "ghcr.io/acme/project-api:v2");
        assert_eq!(history[1].tag_or_digest, "ghcr.io/acme/project-api:v3");
    }

    #[tokio::test]
    async fn pull_failure_aborts_before_touching_manifest_or_systemd() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        runtime.set_fail_image_pull(true);
        let systemd = MockSystemdUserCli::new();
        let config = HostConfig::default();

        let err = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("newtag"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert!(matches!(err, HostctlError::IoError(_)));
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:production"
        );
        assert!(!user_dir.join("hostctl-svc-api.service").exists());
        assert!(systemd.restart_calls.lock().unwrap().is_empty());
        assert!(*systemd.daemon_reload_calls.lock().unwrap() == 0);
        assert!(load_history(&root, "api").unwrap().is_empty());
    }

    #[tokio::test]
    async fn restart_failure_auto_rolls_back_to_previous_image() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        systemd.set_fail_next_restarts(1);
        let config = HostConfig::default();

        let err = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("bad"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.exit_code(), 5);
        assert!(matches!(err, HostctlError::DeployRolledBack(_)));

        let manifest = validate_service_app(&root, "api").unwrap();
        assert_eq!(manifest.image, "ghcr.io/acme/project-api:production");
        let unit = fs::read_to_string(user_dir.join("hostctl-svc-api.service")).unwrap();
        assert!(unit.contains("ghcr.io/acme/project-api:production"));
        assert!(!unit.contains(":bad"));
        let history = load_history(&root, "api").unwrap();
        assert_eq!(history.last().unwrap().status, "rolled_back");
        // One failed restart for the target + one successful restart rollback.
        assert_eq!(systemd.restart_calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn health_failure_auto_rolls_back_and_reports_detail() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        runtime.push_health_results([HealthStatus::Unhealthy]);
        let systemd = MockSystemdUserCli::new();
        let config = HostConfig::default();

        let err = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("sick"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.exit_code(), 5);
        assert!(err.to_string().contains("rolled back"));
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:production"
        );
        // Two exec calls: failed target health, then healthy rollback check.
        assert_eq!(runtime.exec_calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn rollback_failure_returns_exit_code_6() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        // First restart (target) and second restart (rollback) both fail.
        systemd.set_fail_next_restarts(2);
        let config = HostConfig::default();

        let err = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("bad"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.exit_code(), 6);
        assert!(matches!(err, HostctlError::RollbackFailed(_)));
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:production"
        );
    }

    #[tokio::test]
    async fn manual_rollback_switches_to_previous_healthy_release() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        let config = HostConfig::default();

        for tag in ["v1", "v2"] {
            ServiceDeployer::deploy_with_timing(
                &root,
                "api",
                Some(tag),
                &config,
                &runtime,
                &systemd,
                &user_dir,
                false,
                &fast_timing(),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:v2"
        );

        let result = ServiceDeployer::rollback(
            &root,
            "api",
            None,
            &config,
            &runtime,
            &systemd,
            &user_dir,
            false,
            &fast_timing(),
        )
        .await
        .unwrap();
        assert_eq!(result.release, "v1");
        assert_eq!(result.image, "ghcr.io/acme/project-api:v1");
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:v1"
        );
        let unit = fs::read_to_string(user_dir.join("hostctl-svc-api.service")).unwrap();
        assert!(unit.contains("ghcr.io/acme/project-api:v1"));
    }

    #[tokio::test]
    async fn dry_run_does_not_pull_or_write() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        setup(&root, &user_dir, "ghcr.io/acme/project-api:production");
        let runtime = MockContainerRuntimeCli::new();
        let systemd = MockSystemdUserCli::new();
        let config = HostConfig::default();

        let result = ServiceDeployer::deploy_with_timing(
            &root,
            "api",
            Some("dry"),
            &config,
            &runtime,
            &systemd,
            &user_dir,
            true,
            &fast_timing(),
        )
        .await
        .unwrap();
        assert!(result.dry_run);
        assert_eq!(result.image, "ghcr.io/acme/project-api:dry");
        assert!(runtime.image_pull_calls.lock().unwrap().is_empty());
        assert!(!user_dir.join("hostctl-svc-api.service").exists());
        assert_eq!(
            validate_service_app(&root, "api").unwrap().image,
            "ghcr.io/acme/project-api:production"
        );
    }
}
