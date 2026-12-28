//! Atomic static release deployment and rollback (SPEC-10, SPEC-09.R11).
//!
//! Releases live under `@statics/<app>/releases/<timestamp>-<id>/` and the
//! active release is selected by atomically swapping the `current` symlink.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{atomic_symlink, ensure_dir_default, remove_dir_all, write_atomic};
use crate::manifest::{validate_name, StaticAppManifest};

use super::archive::{self, copy_source_dir, extract_archive};

const CURRENT_LINK: &str = "current";
const CURRENT_MARKER: &str = ".hostctl-current";

/// Result of a static release deployment.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticDeployResult {
    pub app: String,
    pub release: String,
    pub previous: Option<String>,
    pub current: String,
    pub pruned: Vec<String>,
    pub dry_run: bool,
}

/// Result of switching the active static release.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticRollbackResult {
    pub app: String,
    pub release: String,
    pub previous: Option<String>,
    pub current: String,
}

/// Static release deployer / rollback manager.
pub struct StaticDeployer;

impl StaticDeployer {
    /// Deploy a local directory or archive to an existing static app at the
    /// current UTC timestamp.
    pub fn deploy(
        root: &Path,
        app_name: &str,
        source: &Path,
        release_hint: Option<&str>,
        config: &HostConfig,
        dry_run: bool,
    ) -> Result<StaticDeployResult> {
        Self::deploy_at(
            root,
            app_name,
            source,
            release_hint,
            config.max_upload_mb,
            config.static_retention as usize,
            Utc::now(),
            dry_run,
        )
    }

    /// Deploy with an explicit clock and retention settings (test-friendly).
    #[allow(clippy::too_many_arguments)]
    pub fn deploy_at(
        root: &Path,
        app_name: &str,
        source: &Path,
        release_hint: Option<&str>,
        max_upload_mb: u32,
        retention: usize,
        now: DateTime<Utc>,
        dry_run: bool,
    ) -> Result<StaticDeployResult> {
        validate_static_app(root, app_name)?;
        validate_source_exists(source)?;

        let app_dir = root.join("@statics").join(app_name);
        let releases_dir = app_dir.join("releases");
        let previous = resolve_current_release(&app_dir)?;

        if dry_run {
            // Fully validate archive/directory safety without touching the app
            // tree: run the same extraction/copy path into a throwaway tempdir.
            let temp = tempfile::tempdir().map_err(|e| {
                HostctlError::io_error(format!("Failed to create temp dir: {}", e))
            })?;
            if source.is_dir() {
                copy_source_dir(source, temp.path())?;
            } else {
                extract_archive(source, temp.path(), max_upload_mb)?;
            }
            let release = allocate_release_id(&releases_dir, &build_release_id(now, release_hint));
            return Ok(StaticDeployResult {
                app: app_name.to_string(),
                release: release.clone(),
                previous,
                current: release,
                pruned: Vec::new(),
                dry_run: true,
            });
        }

        ensure_dir_default(&releases_dir)?;
        let release =
            allocate_release_id(&releases_dir, &build_release_id(now, release_hint));

        let staging_name = format!(".staging-{}", Uuid::new_v4());
        let staging_dir = releases_dir.join(staging_name);
        ensure_dir_default(&staging_dir)?;

        let extract_result = if source.is_dir() {
            copy_source_dir(source, &staging_dir)
        } else {
            extract_archive(source, &staging_dir, max_upload_mb)
        };
        if let Err(err) = extract_result {
            let _ = remove_dir_all(&staging_dir);
            return Err(err);
        }

        let release_dir = releases_dir.join(&release);
        if let Err(err) = fs::rename(&staging_dir, &release_dir) {
            let _ = remove_dir_all(&staging_dir);
            return Err(HostctlError::io_error(format!(
                "Failed to finalize static release '{}': {}",
                release, err
            )));
        }

        if let Err(err) = atomic_symlink(
            &Path::new("releases").join(&release),
            &app_dir.join(CURRENT_LINK),
        )
        .and_then(|()| record_current_marker(&app_dir, &release))
        {
            // The new release was never promoted; remove the orphan so it does
            // not appear in release history as a valid rollback target.
            let _ = remove_dir_all(&release_dir);
            return Err(err);
        }

        let pruned = prune_releases(&releases_dir, &release, retention)?;

        Ok(StaticDeployResult {
            app: app_name.to_string(),
            release: release.clone(),
            previous,
            current: release,
            pruned,
            dry_run: false,
        })
    }

    /// Roll back to the previous release (or an explicit release id).
    /// Only flips the `current` symlink atomically; Caddy needs no reload.
    pub fn rollback(
        root: &Path,
        app_name: &str,
        target: Option<&str>,
    ) -> Result<StaticRollbackResult> {
        Self::rollback_with_options(root, app_name, target, false)
    }

    /// Roll back, optionally without mutating `current` (dry run).
    pub fn rollback_with_options(
        root: &Path,
        app_name: &str,
        target: Option<&str>,
        dry_run: bool,
    ) -> Result<StaticRollbackResult> {
        validate_static_app(root, app_name)?;
        let app_dir = root.join("@statics").join(app_name);
        let releases_dir = app_dir.join("releases");
        if !releases_dir.is_dir() {
            return Err(HostctlError::not_found(format!(
                "Static app '{}' has no releases",
                app_name
            )));
        }

        let current = resolve_current_release(&app_dir)?;
        let release_ids = list_release_ids(&releases_dir)?;

        let target_id = match target {
            Some(requested) => {
                validate_release_id(requested)?;
                if !release_ids.iter().any(|id| id == requested) {
                    return Err(HostctlError::not_found(format!(
                        "Release '{}' not found for static app '{}'",
                        requested, app_name
                    )));
                }
                requested.to_string()
            }
            None => {
                let current_id = current.clone().ok_or_else(|| {
                    HostctlError::not_found(format!(
                        "Static app '{}' has no active release to roll back from",
                        app_name
                    ))
                })?;
                let pos = release_ids
                    .iter()
                    .position(|id| id == &current_id)
                    .ok_or_else(|| {
                        HostctlError::not_found(format!(
                            "Active release '{}' is not present in releases/",
                            current_id
                        ))
                    })?;
                if pos == 0 {
                    return Err(HostctlError::not_found(format!(
                        "No previous release exists for static app '{}'",
                        app_name
                    )));
                }
                release_ids[pos - 1].clone()
            }
        };

        if !dry_run {
            atomic_symlink(
                &Path::new("releases").join(&target_id),
                &app_dir.join(CURRENT_LINK),
            )?;
            record_current_marker(&app_dir, &target_id)?;
        }

        Ok(StaticRollbackResult {
            app: app_name.to_string(),
            release: target_id.clone(),
            previous: current,
            current: target_id,
        })
    }
}

/// Load and validate `@statics/<app>/app.json`, producing helpful errors when
/// the name belongs to a web service or does not exist.
pub fn validate_static_app(root: &Path, app_name: &str) -> Result<StaticAppManifest> {
    validate_name(app_name)?;
    let app_dir = root.join("@statics").join(app_name);
    let manifest_path = app_dir.join("app.json");
    if !manifest_path.is_file() {
        let service_manifest = root
            .join("@web-services")
            .join(app_name)
            .join("app.json");
        if service_manifest.is_file() {
            return Err(HostctlError::Unsupported(format!(
                "App '{}' is a web service; use --tag for service deployments",
                app_name
            )));
        }
        return Err(HostctlError::not_found(format!(
            "Static app '{}' not found at {}",
            app_name,
            app_dir.display()
        )));
    }

    let content = fs::read_to_string(&manifest_path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read static manifest {}: {}",
            manifest_path.display(),
            e
        ))
    })?;
    let manifest: StaticAppManifest = serde_json::from_str(&content).map_err(|e| {
        HostctlError::validation(format!(
            "Invalid static app manifest {}: {}",
            manifest_path.display(),
            e
        ))
    })?;
    manifest.validate_syntax()?;
    if manifest.base.name != app_name {
        return Err(HostctlError::validation(format!(
            "Static app directory '{}' does not match manifest name '{}'",
            app_name, manifest.base.name
        )));
    }
    Ok(manifest)
}

fn validate_source_exists(source: &Path) -> Result<()> {
    let metadata = fs::metadata(source).map_err(|e| {
        HostctlError::not_found(format!(
            "Deploy source '{}' is not accessible: {}",
            source.display(),
            e
        ))
    })?;
    if !metadata.is_dir() && !metadata.is_file() {
        return Err(HostctlError::validation(format!(
            "Deploy source '{}' must be a directory or archive file",
            source.display()
        )));
    }
    Ok(())
}

fn build_release_id(now: DateTime<Utc>, hint: Option<&str>) -> String {
    let timestamp = now.format("%Y%m%d-%H%M%S").to_string();
    let suffix = hint
        .and_then(sanitize_release_hint)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string()[..7].to_string());
    format!("{}-{}", timestamp, suffix)
}

fn sanitize_release_hint(hint: &str) -> Option<String> {
    let filtered: String = hint
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let trimmed = filtered.trim_matches('.').to_string();
    if trimmed.is_empty() || trimmed == ".." {
        return None;
    }
    // SPEC-10 uses <shortSha> in release directory names. Keep descriptive
    // tags intact but shorten full hexadecimal Git SHAs to 7 characters.
    if trimmed.len() > 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed.chars().take(7).collect());
    }
    Some(trimmed.chars().take(64).collect())
}

fn allocate_release_id(releases_dir: &Path, base: &str) -> String {
    if !releases_dir.join(base).exists() {
        return base.to_string();
    }
    let mut counter = 2u32;
    loop {
        let candidate = format!("{}-{}", base, counter);
        if !releases_dir.join(&candidate).exists() {
            return candidate;
        }
        counter += 1;
    }
}

fn validate_release_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.starts_with('.')
        || id.contains(['/', '\\', '\0'])
    {
        return Err(HostctlError::path_traversal(format!(
            "Invalid release identifier '{}'",
            id
        )));
    }
    Ok(())
}

fn list_release_ids(releases_dir: &Path) -> Result<Vec<String>> {
    if !releases_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    let entries = fs::read_dir(releases_dir).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read releases directory {}: {}",
            releases_dir.display(),
            e
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            HostctlError::io_error(format!("Failed to read release entry: {}", e))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| {
            HostctlError::io_error(format!("Failed to inspect release entry: {}", e))
        })?;
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            ids.push(name);
        }
    }
    ids.sort();
    Ok(ids)
}

/// Resolve the active release id from `current` (symlink on Unix; sidecar
/// marker fallback for unprivileged Windows development copies).
pub fn resolve_current_release(app_dir: &Path) -> Result<Option<String>> {
    let current = app_dir.join(CURRENT_LINK);
    let meta = match fs::symlink_metadata(&current) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(HostctlError::io_error(format!(
                "Failed to inspect current release {}: {}",
                current.display(),
                e
            )))
        }
    };

    if meta.file_type().is_symlink() {
        let target = fs::read_link(&current).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read current release symlink {}: {}",
                current.display(),
                e
            ))
        })?;
        return Ok(target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()));
    }

    let marker = app_dir.join(CURRENT_MARKER);
    match fs::read_to_string(&marker) {
        Ok(value) => {
            let id = value.trim();
            if id.is_empty() {
                Ok(None)
            } else {
                Ok(Some(id.to_string()))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(HostctlError::io_error(format!(
            "Failed to read current release marker {}: {}",
            marker.display(),
            e
        ))),
    }
}

/// Record a sidecar marker only when the platform fell back to copying the
/// release directory instead of creating a real `current` symlink (unprivileged
/// Windows). On Unix (and privileged Windows) `current` is the source of truth
/// and no extra files are written inside the app directory.
fn record_current_marker(app_dir: &Path, release: &str) -> Result<()> {
    let current = app_dir.join(CURRENT_LINK);
    let is_real_symlink = fs::symlink_metadata(&current)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false);
    let marker = app_dir.join(CURRENT_MARKER);
    if is_real_symlink {
        if marker.exists() {
            let _ = fs::remove_file(&marker);
        }
        return Ok(());
    }
    write_atomic(&marker, release.as_bytes())
}

fn prune_releases(
    releases_dir: &Path,
    current_release: &str,
    retention: usize,
) -> Result<Vec<String>> {
    let keep_count = retention.max(1);
    let ids = list_release_ids(releases_dir)?;
    let mut keep: HashSet<String> = ids
        .iter()
        .rev()
        .take(keep_count)
        .cloned()
        .collect();
    // Never delete the release currently targeted by `current`.
    keep.insert(current_release.to_string());

    let mut pruned = Vec::new();
    for id in ids {
        if keep.contains(&id) {
            continue;
        }
        let path = releases_dir.join(&id);
        remove_dir_all(&path)?;
        pruned.push(id);
    }
    Ok(pruned)
}

/// Path helper for tests and CLI output.
pub fn static_release_dir(root: &Path, app_name: &str, release: &str) -> PathBuf {
    root.join("@statics")
        .join(app_name)
        .join("releases")
        .join(release)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    use chrono::TimeZone;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tempfile::TempDir;

    fn setup_static_app(root: &Path) {
        let app_dir = root.join("@statics/app");
        fs::create_dir_all(&app_dir).unwrap();
        let manifest = serde_json::json!({
            "schemaVersion": 1,
            "name": "app",
            "type": "static",
            "enabled": true,
            "domains": ["app.example.com"],
            "spa": true
        });
        fs::write(
            app_dir.join("app.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn source_dir(root: &Path, name: &str, content: &str) -> PathBuf {
        let dir = root.join("sources").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index.html"), content).unwrap();
        fs::write(dir.join("robots.txt"), "User-agent: *\n").unwrap();
        dir
    }

    fn time(secs: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 10, 14, 0, 0).unwrap()
            + chrono::Duration::seconds(secs as i64)
    }

    /// Build tar entries directly from raw headers so tests can encode
    /// hostile names such as `../escape.txt` bypassing the `tar` crate's
    /// safe builder validation.
    fn raw_tar_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(100);
        header[..name_len].copy_from_slice(&name_bytes[..name_len]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum: u32 = header.iter().map(|b| *b as u32).sum();
        let cksum = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(cksum.as_bytes());

        let mut out = Vec::new();
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let remainder = data.len() % 512;
        if remainder != 0 {
            out.resize(out.len() + (512 - remainder), 0);
        }
        out
    }

    fn tar_gz_bundle(path: &Path, files: &[(&str, &[u8])]) {
        let mut tar_bytes = Vec::new();
        for (name, data) in files {
            tar_bytes.extend_from_slice(&raw_tar_entry(name, data));
        }
        tar_bytes.extend_from_slice(&[0u8; 1024]);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let bytes = encoder.finish().unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn deploy_directory_and_rollback_by_previous_and_id() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let src1 = source_dir(root, "v1", "v1");
        let src2 = source_dir(root, "v2", "v2");

        let first = StaticDeployer::deploy_at(
            root,
            "app",
            &src1,
            Some("1111111"),
            50,
            5,
            time(0),
            false,
        )
        .unwrap();
        assert_eq!(first.release, "20261210-140000-1111111");
        assert_eq!(first.previous, None);
        assert_eq!(
            fs::read_to_string(static_release_dir(root, "app", &first.release).join("index.html"))
                .unwrap(),
            "v1"
        );

        let second = StaticDeployer::deploy_at(
            root,
            "app",
            &src2,
            Some("2222222"),
            50,
            5,
            time(30),
            false,
        )
        .unwrap();
        assert_eq!(second.previous.as_deref(), Some(first.release.as_str()));
        assert_eq!(
            resolve_current_release(&root.join("@statics/app")).unwrap(),
            Some(second.release.clone())
        );

        let rolled_back = StaticDeployer::rollback(root, "app", None).unwrap();
        assert_eq!(rolled_back.current, first.release);
        assert_eq!(rolled_back.previous.as_deref(), Some(second.release.as_str()));
        assert_eq!(
            resolve_current_release(&root.join("@statics/app")).unwrap(),
            Some(first.release.clone())
        );
        assert_eq!(
            fs::read_to_string(root.join("@statics/app/current/index.html")).unwrap(),
            "v1"
        );

        let forward = StaticDeployer::rollback(root, "app", Some(&second.release)).unwrap();
        assert_eq!(forward.current, second.release);
        assert_eq!(
            fs::read_to_string(root.join("@statics/app/current/index.html")).unwrap(),
            "v2"
        );
    }

    #[test]
    fn deploy_archive_extracts_release() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let archive = temp.path().join("app-abc1234.tar.gz");
        tar_gz_bundle(
            &archive,
            &[
                ("index.html", b"<html>archive</html>"),
                ("assets/app.js", b"console.log(1)"),
            ],
        );

        let result = StaticDeployer::deploy_at(
            root,
            "app",
            &archive,
            Some("abcdef1234567890abcdef1234567890abcdef12"),
            50,
            5,
            time(0),
            false,
        )
        .unwrap();
        assert_eq!(result.release, "20261210-140000-abcdef1");
        assert_eq!(
            fs::read_to_string(
                static_release_dir(root, "app", &result.release).join("assets/app.js")
            )
            .unwrap(),
            "console.log(1)"
        );
    }

    #[test]
    fn retention_prunes_oldest_releases() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let src = source_dir(root, "v1", "v1");

        let mut releases = Vec::new();
        for (idx, hint) in ["aaa", "bbb", "ccc"].iter().enumerate() {
            let result = StaticDeployer::deploy_at(
                root,
                "app",
                &src,
                Some(hint),
                50,
                2,
                time(idx as u32 * 30),
                false,
            )
            .unwrap();
            releases.push(result.release);
        }
        assert!(!static_release_dir(root, "app", &releases[0]).exists());
        assert!(static_release_dir(root, "app", &releases[1]).exists());
        assert!(static_release_dir(root, "app", &releases[2]).exists());
        assert_eq!(
            resolve_current_release(&root.join("@statics/app")).unwrap(),
            Some(releases[2].clone())
        );
    }

    #[test]
    fn slip_archive_leaves_no_release_or_current() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let archive = temp.path().join("evil.tar.gz");
        tar_gz_bundle(&archive, &[("../escape.txt", b"evil")]);

        let err = StaticDeployer::deploy_at(
            root,
            "app",
            &archive,
            Some("evil"),
            50,
            5,
            time(0),
            false,
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(!root.join("@statics/app/current").exists());
        assert!(!root.join("@statics/app/releases/20261210-140000-evil").exists());
        let releases_dir = root.join("@statics/app/releases");
        if releases_dir.is_dir() {
            let leftover: Vec<_> = fs::read_dir(&releases_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with('.'))
                .collect();
            assert!(leftover.is_empty(), "unexpected releases: {:?}", leftover);
        }
        assert!(!temp.path().join("sources/escape.txt").exists());
    }

    #[test]
    fn dry_run_does_not_create_release_tree() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let src = source_dir(root, "v1", "v1");

        let result = StaticDeployer::deploy_at(
            root,
            "app",
            &src,
            Some("dry"),
            50,
            5,
            time(0),
            true,
        )
        .unwrap();
        assert!(result.dry_run);
        assert_eq!(result.release, "20261210-140000-dry");
        assert!(!root.join("@statics/app/releases").exists());
        assert!(!root.join("@statics/app/current").exists());
    }

    #[test]
    fn rollback_without_history_fails() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        setup_static_app(root);
        let err = StaticDeployer::rollback(root, "app", None).unwrap_err();
        assert_eq!(err.exit_code(), 1);
    }
}
