//! Compressed logical backups, retention pruning, external hooks,
//! pre-restore safety snapshots and restore execution (SPEC-06.R9/R11).

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use serde::Serialize;

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, SECRET_FILE_MODE};
use crate::manifest::{BackupConfig, DatabaseEngine, DatabaseEngineManifest};

use super::credentials::parse_env_value;
use super::quadlet::resolve_host_path;
use super::runtime::DatabaseRuntime;
use super::{backups_dir, container_name, engine_config_dir, mariadb, postgres};

/// Effective backup config after applying optional host-level overrides.
pub fn effective_backup_config(host: &HostConfig, manifest: &DatabaseEngineManifest) -> BackupConfig {
    let mut cfg = manifest.backup.clone();
    if let Some(overrides) = &host.backup {
        if let Some(enabled) = overrides.enabled {
            cfg.enabled = enabled;
        }
        if let Some(cron) = &overrides.schedule_cron {
            cfg.schedule_cron = cron.clone();
        }
        if let Some(days) = overrides.retention_days {
            cfg.retention_days = days;
        }
        if let Some(hook) = &overrides.external_hook {
            cfg.external_hook = Some(hook.clone());
        }
    }
    cfg
}

/// Validate `backup.externalHook` (SPEC-06.R9, CONST-09):
/// must be an absolute executable file path outside `@statics/*` and
/// `@web-services/*`.
pub fn validate_external_hook(root: &Path, hook: &str) -> Result<PathBuf> {
    let trimmed = hook.trim();
    if trimmed.is_empty() {
        return Err(HostctlError::validation(
            "backup.externalHook must not be empty".to_string(),
        ));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(HostctlError::validation(format!(
            "backup.externalHook '{}' must be an absolute path",
            trimmed
        )));
    }

    let canonical_hook = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    for forbidden in ["@statics", "@web-services"] {
        let dir = root.join(forbidden);
        let canonical_dir = fs::canonicalize(&dir).unwrap_or(dir);
        if canonical_hook.starts_with(&canonical_dir) {
            return Err(HostctlError::validation(format!(
                "backup.externalHook must not live inside {} (CONST-09)",
                forbidden
            )));
        }
    }

    if !path.is_file() {
        return Err(HostctlError::validation(format!(
            "backup.externalHook '{}' does not exist or is not a file",
            trimmed
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to stat backup.externalHook '{}': {}",
                    trimmed, e
                ))
            })?
            .permissions()
            .mode();
        if mode & 0o111 == 0 {
            return Err(HostctlError::validation(format!(
                "backup.externalHook '{}' must be executable",
                trimmed
            )));
        }
    }

    Ok(path)
}

/// Build a backup filename `<engine>-YYYYMMDD-HHMMSS[-suffix].sql.gz`.
pub fn backup_filename(
    engine: DatabaseEngine,
    timestamp: DateTime<Utc>,
    suffix: Option<&str>,
) -> String {
    let stamp = timestamp.format("%Y%m%d-%H%M%S");
    match suffix {
        Some(suffix) if !suffix.is_empty() => {
            format!("{}-{}-{}.sql.gz", engine.as_str(), stamp, suffix)
        }
        _ => format!("{}-{}.sql.gz", engine.as_str(), stamp),
    }
}

/// Choose a unique path for safety snapshots so a rapid second restore never
/// overwrites an earlier snapshot.
fn unique_output_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let stem = filename.trim_end_matches(".sql.gz");
    for n in 2..10_000 {
        let candidate = dir.join(format!("{}-{}.sql.gz", stem, n));
        if !candidate.exists() {
            return candidate;
        }
    }
    // Extremely unlikely fallback; still safe and unique.
    dir.join(format!("{}-{}.sql.gz", stem, uuid::Uuid::new_v4()))
}

fn parse_backup_timestamp(engine: DatabaseEngine, filename: &str) -> Option<DateTime<Utc>> {
    let prefix = format!("{}-", engine.as_str());
    let rest = filename.strip_prefix(&prefix)?;
    let rest = rest.strip_suffix(".sql.gz")?;
    if rest.len() < 15 {
        return None;
    }
    let stamp = &rest[..15];
    let naive = NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok()?;
    Some(naive.and_utc())
}

fn file_modified_utc(path: &Path) -> Option<DateTime<Utc>> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Utc>::from(modified))
}

/// Prune backup files older than `retention_days`, returning removed filenames.
/// `keep` (if provided) is never deleted.
pub fn prune_backups(
    dir: &Path,
    engine: DatabaseEngine,
    retention_days: u32,
    now: DateTime<Utc>,
    keep: Option<&Path>,
) -> Result<Vec<String>> {
    if retention_days == 0 || !dir.exists() {
        return Ok(Vec::new());
    }
    let cutoff = now - Duration::days(retention_days as i64);
    let keep_abs = keep.map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));

    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to read backups directory {}: {}",
                dir.display(),
                e
            ))
        })?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());

    let prefix = format!("{}-", engine.as_str());
    let mut removed = Vec::new();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) || !name.ends_with(".sql.gz") {
            continue;
        }
        if let Some(keep_abs) = &keep_abs {
            let entry_abs = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if &entry_abs == keep_abs {
                continue;
            }
        }
        let old = match parse_backup_timestamp(engine, &name) {
            Some(ts) => ts < cutoff,
            None => file_modified_utc(&path).map(|ts| ts < cutoff).unwrap_or(false),
        };
        if old {
            fs::remove_file(&path).map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to prune backup {}: {}",
                    path.display(),
                    e
                ))
            })?;
            removed.push(name);
        }
    }
    Ok(removed)
}

/// Result of a backup run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub engine: String,
    pub file: String,
    pub created_at: String,
    pub bytes: u64,
    pub pruned: Vec<String>,
    pub external_hook_invoked: bool,
    pub dry_run: bool,
}

/// Options controlling one backup invocation.
#[derive(Debug, Clone)]
pub struct BackupOptions {
    pub timestamp: DateTime<Utc>,
    pub suffix: Option<String>,
    pub unique_path: bool,
    pub prune: bool,
    pub invoke_hook: bool,
    pub dry_run: bool,
}

impl BackupOptions {
    pub fn now() -> Self {
        Self {
            timestamp: Utc::now(),
            suffix: None,
            unique_path: false,
            prune: true,
            invoke_hook: true,
            dry_run: false,
        }
    }
}

fn load_engine_env_password(root: &Path, engine: DatabaseEngine) -> Result<String> {
    let path = engine_config_dir(root, engine).join("deployment.env");
    let content = fs::read_to_string(&path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to read database env file {}: {}",
            path.display(),
            e
        ))
    })?;
    let key = match engine {
        DatabaseEngine::Postgres => "POSTGRES_PASSWORD",
        DatabaseEngine::MariaDB => "MARIADB_ROOT_PASSWORD",
    };
    parse_env_value(&content, key).ok_or_else(|| {
        HostctlError::validation(format!(
            "Database env file {} does not contain {}",
            path.display(),
            key
        ))
    })
}

/// Run a compressed logical backup for an engine.
pub fn backup_engine_with_options(
    root: &Path,
    host_config: &HostConfig,
    manifest: &DatabaseEngineManifest,
    runtime: &dyn DatabaseRuntime,
    options: &BackupOptions,
) -> Result<BackupResult> {
    manifest.validate_syntax()?;
    let engine = manifest.engine;
    let backup_cfg = effective_backup_config(host_config, manifest);

    let hook = match &backup_cfg.external_hook {
        Some(hook) if options.invoke_hook || options.dry_run => {
            Some(validate_external_hook(root, hook)?)
        }
        _ => None,
    };

    let dir = backups_dir(root, engine);
    let filename = backup_filename(engine, options.timestamp, options.suffix.as_deref());
    let output = if options.unique_path {
        unique_output_path(&dir, &filename)
    } else {
        dir.join(&filename)
    };

    let created_at = options
        .timestamp
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    if options.dry_run {
        return Ok(BackupResult {
            engine: engine.as_str().to_string(),
            file: output.to_string_lossy().into_owned(),
            created_at,
            bytes: 0,
            pruned: Vec::new(),
            external_hook_invoked: false,
            dry_run: true,
        });
    }

    ensure_dir_default(&dir)?;
    let container = container_name(engine);
    let dump_args = match engine {
        DatabaseEngine::Postgres => postgres::dump_args(),
        DatabaseEngine::MariaDB => {
            let password = load_engine_env_password(root, engine)?;
            mariadb::dump_args(&password)
        }
    };

    runtime.dump_gzip(&container, &dump_args, &output)?;
    let bytes = fs::metadata(&output)
        .map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to stat backup {}: {}",
                output.display(),
                e
            ))
        })?
        .len();

    let pruned = if options.prune {
        prune_backups(
            &dir,
            engine,
            backup_cfg.retention_days,
            options.timestamp,
            Some(&output),
        )?
    } else {
        Vec::new()
    };

    let mut external_hook_invoked = false;
    if options.invoke_hook {
        if let Some(hook) = &hook {
            runtime.run_external_hook(hook, &output)?;
            external_hook_invoked = true;
        }
    }

    Ok(BackupResult {
        engine: engine.as_str().to_string(),
        file: output.to_string_lossy().into_owned(),
        created_at,
        bytes,
        pruned,
        external_hook_invoked,
        dry_run: false,
    })
}

/// Run a backup using the current time.
pub fn backup_engine(
    root: &Path,
    host_config: &HostConfig,
    manifest: &DatabaseEngineManifest,
    runtime: &dyn DatabaseRuntime,
    dry_run: bool,
) -> Result<BackupResult> {
    let mut options = BackupOptions::now();
    options.dry_run = dry_run;
    backup_engine_with_options(root, host_config, manifest, runtime, &options)
}

/// Result of a restore operation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub engine: String,
    pub restored_from: String,
    pub safety_snapshot: String,
    pub dry_run: bool,
}

/// Take a pre-restore safety snapshot (without pruning or hooks), then restore
/// `backup_file` into the engine container. The caller must have validated the
/// destructive confirmation gate before calling this function.
pub fn restore_engine(
    root: &Path,
    host_config: &HostConfig,
    manifest: &DatabaseEngineManifest,
    runtime: &dyn DatabaseRuntime,
    backup_file: &Path,
    dry_run: bool,
) -> Result<RestoreResult> {
    manifest.validate_syntax()?;
    let engine = manifest.engine;

    if !backup_file.is_file() {
        return Err(HostctlError::not_found(format!(
            "Backup file not found: {}",
            backup_file.display()
        )));
    }

    let snapshot_options = BackupOptions {
        timestamp: Utc::now(),
        suffix: Some("pre-restore".to_string()),
        unique_path: true,
        prune: false,
        invoke_hook: false,
        dry_run,
    };
    let snapshot = backup_engine_with_options(root, host_config, manifest, runtime, &snapshot_options)?;

    if dry_run {
        return Ok(RestoreResult {
            engine: engine.as_str().to_string(),
            restored_from: backup_file.to_string_lossy().into_owned(),
            safety_snapshot: snapshot.file,
            dry_run: true,
        });
    }

    let container = container_name(engine);
    let args = match engine {
        DatabaseEngine::Postgres => postgres::restore_args(),
        DatabaseEngine::MariaDB => {
            let password = load_engine_env_password(root, engine)?;
            mariadb::restore_args(&password)
        }
    };
    runtime.restore_gzip(&container, &args, backup_file)?;

    Ok(RestoreResult {
        engine: engine.as_str().to_string(),
        restored_from: backup_file.to_string_lossy().into_owned(),
        safety_snapshot: snapshot.file,
        dry_run: false,
    })
}

/// Resolve a manifest storage hostPath to an absolute path (helper for tests
/// and callers that need to ensure data directories exist).
pub fn ensure_engine_data_dir(root: &Path, manifest: &DatabaseEngineManifest) -> Result<PathBuf> {
    let path = PathBuf::from(resolve_host_path(root, &manifest.storage.host_path));
    ensure_dir_default(&path)?;
    Ok(path)
}

/// Read a `KEY=VALUE` from the engine env file (exposed for provisioning).
pub fn engine_env_password(root: &Path, engine: DatabaseEngine) -> Result<String> {
    load_engine_env_password(root, engine)
}

/// Secret file mode constant re-exported for backup tests.
pub const BACKUP_FILE_MODE: u32 = SECRET_FILE_MODE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::runtime::MockDatabaseRuntime;
    use crate::database::{postgres, save_engine_manifest};
    use crate::core::fs::write_secret;
    use tempfile::TempDir;

    fn setup_postgres(temp: &TempDir) -> (PathBuf, HostConfig, DatabaseEngineManifest) {
        let root = temp.path().join("root");
        let manifest = postgres::default_manifest();
        save_engine_manifest(&root, &manifest).unwrap();
        let env_path = engine_config_dir(&root, DatabaseEngine::Postgres).join("deployment.env");
        write_secret(&env_path, postgres::render_env_file("superpw").as_bytes()).unwrap();
        (root, HostConfig::default(), manifest)
    }

    #[test]
    fn backup_writes_compressed_0600_file_and_prunes_old() {
        let temp = TempDir::new().unwrap();
        let (root, host, manifest) = setup_postgres(&temp);
        let dir = backups_dir(&root, DatabaseEngine::Postgres);
        ensure_dir_default(&dir).unwrap();
        let old = dir.join("postgres-20200101-020000.sql.gz");
        fs::write(&old, b"old").unwrap();

        let runtime = MockDatabaseRuntime::new();
        let ts = DateTime::parse_from_rfc3339("2026-12-28T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let result = backup_engine_with_options(
            &root,
            &host,
            &manifest,
            &runtime,
            &BackupOptions {
                timestamp: ts,
                suffix: None,
                unique_path: false,
                prune: true,
                invoke_hook: true,
                dry_run: false,
            },
        )
        .unwrap();

        let path = PathBuf::from(&result.file);
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "postgres-20261228-020000.sql.gz"
        );
        assert!(path.is_file());
        assert!(!old.exists());
        assert_eq!(result.pruned, vec!["postgres-20200101-020000.sql.gz"]);
        assert_eq!(runtime.dump_calls.lock().unwrap().len(), 1);
        let (_container, args, _out) = runtime.dump_calls.lock().unwrap()[0].clone();
        assert!(args.contains(&"pg_dumpall".to_string()));

        // Decompress and verify payload.
        let file = fs::File::open(&path).unwrap();
        let mut decoder = flate2::read::GzDecoder::new(file);
        let mut content = String::new();
        use std::io::Read;
        decoder.read_to_string(&mut content).unwrap();
        assert!(content.contains("mock database dump"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn backup_invokes_valid_external_hook_and_rejects_app_dir_hook() {
        let temp = TempDir::new().unwrap();
        let (root, mut host, manifest) = setup_postgres(&temp);
        let hook = temp.path().join("hook.sh");
        fs::write(&hook, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        host.backup = Some(crate::core::config::HostBackupConfig {
            enabled: None,
            schedule_cron: None,
            retention_days: None,
            external_hook: Some(hook.to_string_lossy().into_owned()),
        });

        let runtime = MockDatabaseRuntime::new();
        let result = backup_engine(&root, &host, &manifest, &runtime, false).unwrap();
        assert!(result.external_hook_invoked);
        let calls = runtime.hook_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, hook);
        assert_eq!(calls[0].1, PathBuf::from(&result.file));
        drop(calls);

        // Hooks inside @web-services are forbidden (CONST-09).
        let app_dir = root.join("@web-services/app");
        fs::create_dir_all(&app_dir).unwrap();
        let bad_hook = app_dir.join("hook.sh");
        fs::write(&bad_hook, b"#!/bin/sh\n").unwrap();
        let err = validate_external_hook(&root, &bad_hook.to_string_lossy()).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn backup_rejects_non_executable_external_hook() {
        let temp = TempDir::new().unwrap();
        let (root, _, _) = setup_postgres(&temp);
        let hook = temp.path().join("hook.sh");
        fs::write(&hook, b"#!/bin/sh\nexit 0\n").unwrap();
        let err = validate_external_hook(&root, &hook.to_string_lossy()).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("executable"));
    }

    #[test]
    fn backup_rejects_relative_external_hook() {
        let temp = TempDir::new().unwrap();
        let (root, _, _) = setup_postgres(&temp);
        let err = validate_external_hook(&root, "relative/hook.sh").unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn restore_takes_safety_snapshot_before_restoring() {
        let temp = TempDir::new().unwrap();
        let (root, host, manifest) = setup_postgres(&temp);
        let existing = temp.path().join("chosen.sql.gz");
        fs::write(&existing, b"placeholder").unwrap();
        let runtime = MockDatabaseRuntime::new();

        let result = restore_engine(&root, &host, &manifest, &runtime, &existing, false).unwrap();
        assert!(Path::new(&result.safety_snapshot).is_file());
        assert!(result.safety_snapshot.contains("-pre-restore.sql.gz"));
        assert_ne!(PathBuf::from(&result.safety_snapshot), existing);
        let restore_calls = runtime.restore_calls.lock().unwrap();
        assert_eq!(restore_calls.len(), 1);
        assert_eq!(restore_calls[0].2, existing);
        let (_container, args, _) = restore_calls[0].clone();
        assert!(args.contains(&"psql".to_string()));
        assert!(!args.iter().any(|a| a.contains("ON_ERROR_STOP")));
    }

    #[test]
    fn backup_dry_run_does_not_create_files() {
        let temp = TempDir::new().unwrap();
        let (root, host, manifest) = setup_postgres(&temp);
        let runtime = MockDatabaseRuntime::new();
        let result = backup_engine(&root, &host, &manifest, &runtime, true).unwrap();
        assert!(result.dry_run);
        assert!(!Path::new(&result.file).exists());
        assert!(runtime.dump_calls.lock().unwrap().is_empty());
    }
}
