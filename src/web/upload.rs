//! Multipart archive upload handling and static deploy execution shared by
//! the UI form and the CI/CD deploy API (SPEC-09.R11, SPEC-10).

use std::path::{Path, PathBuf};

use axum::extract::Multipart;
use tokio::io::AsyncWriteExt;

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::core::lock::{acquire_lock, LockType};
use crate::deploy::{StaticDeployer, StaticDeployResult};
use crate::manifest::validate_name;
use crate::web::state::AppState;
use crate::web::sync::sync_root;

/// Maximum size for non-file multipart fields (`_csrf`, `tag`/`release`).
const MAX_FIELD_BYTES: usize = 8 * 1024;

/// Parsed multipart upload retained for the duration of the deploy.
pub struct ReceivedUpload {
    pub csrf: Option<String>,
    pub tag: Option<String>,
    pub filename: Option<String>,
    pub path: Option<PathBuf>,
    _tempdir: Option<tempfile::TempDir>,
}

impl ReceivedUpload {
    pub fn no_file() -> Self {
        Self {
            csrf: None,
            tag: None,
            filename: None,
            path: None,
            _tempdir: None,
        }
    }
}

fn upload_extension(filename: &str) -> Option<&'static str> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") {
        Some(".tar.gz")
    } else if lower.ends_with(".tgz") {
        Some(".tgz")
    } else if lower.ends_with(".tar") {
        Some(".tar")
    } else if lower.ends_with(".zip") {
        Some(".zip")
    } else {
        None
    }
}

fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_string();
    if base.is_empty() {
        "upload.bin".to_string()
    } else {
        base
    }
}

/// Receive multipart fields for a deploy request, streaming the archive to a
/// temp file while enforcing the configured `maxUploadMb` ceiling.
pub async fn receive_multipart(
    mut multipart: Multipart,
    max_upload_mb: u32,
) -> Result<ReceivedUpload> {
    let max_bytes = (max_upload_mb as u64).saturating_mul(1024 * 1024);
    let mut csrf: Option<String> = None;
    let mut tag: Option<String> = None;
    let mut filename: Option<String> = None;
    let mut path: Option<PathBuf> = None;
    let mut tempdir: Option<tempfile::TempDir> = None;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(err) => {
                return Err(HostctlError::validation(format!(
                    "Malformed multipart upload: {}",
                    err
                )))
            }
        };
        let name = field.name().unwrap_or("").to_string();
        // SPEC-10 workflows send `bundle=@...`; the Web UI form sends `file`.
        if name == "file" || name == "bundle" {
            if path.is_some() {
                return Err(HostctlError::validation(
                    "Only one archive file may be uploaded per deploy".to_string(),
                ));
            }
            let raw_name = field.file_name().unwrap_or("upload.tar.gz").to_string();
            let safe_name = sanitize_filename(&raw_name);
            let ext = upload_extension(&safe_name).ok_or_else(|| {
                HostctlError::validation(format!(
                    "Unsupported archive '{}': expected .tar.gz, .tgz, .tar, or .zip",
                    safe_name
                ))
            })?;
            let dir = tempfile::tempdir().map_err(|e| {
                HostctlError::io_error(format!("Failed to create upload temp dir: {}", e))
            })?;
            let dest = dir.path().join(format!("upload{}", ext));
            let mut file = tokio::fs::File::create(&dest).await.map_err(|e| {
                HostctlError::io_error(format!("Failed to create upload temp file: {}", e))
            })?;
            let mut field = field;
            let mut written: u64 = 0;
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        written = written.saturating_add(chunk.len() as u64);
                        if written > max_bytes {
                            return Err(HostctlError::validation(format!(
                                "Upload exceeds maximum size of {} MB",
                                max_upload_mb
                            )));
                        }
                        file.write_all(&chunk).await.map_err(|e| {
                            HostctlError::io_error(format!("Failed to write upload: {}", e))
                        })?;
                    }
                    Ok(None) => break,
                    Err(err) => {
                        return Err(HostctlError::validation(format!(
                            "Failed to read uploaded archive: {}",
                            err
                        )))
                    }
                }
            }
            file.flush().await.map_err(|e| {
                HostctlError::io_error(format!("Failed to flush upload: {}", e))
            })?;
            drop(file);
            if written == 0 {
                return Err(HostctlError::validation(
                    "Uploaded archive is empty".to_string(),
                ));
            }
            filename = Some(safe_name);
            path = Some(dest);
            tempdir = Some(dir);
            continue;
        }

        // Small text fields: `_csrf`, `tag`/`release`.
        let bytes = field.bytes().await.map_err(|err| {
            HostctlError::validation(format!("Failed to read multipart field: {}", err))
        })?;
        if bytes.len() > MAX_FIELD_BYTES {
            return Err(HostctlError::validation(format!(
                "Multipart field '{}' is too large",
                name
            )));
        }
        let value = String::from_utf8_lossy(&bytes).trim().to_string();
        match name.as_str() {
            "_csrf" => csrf = Some(value),
            // SPEC-10 workflows send `release=<sha>`; UI form sends `tag`.
            "tag" | "release" => {
                if !value.is_empty() {
                    tag = Some(value);
                }
            }
            _ => {}
        }
    }

    Ok(ReceivedUpload {
        csrf,
        tag,
        filename,
        path,
        _tempdir: tempdir,
    })
}

/// Acquire the exclusive lock, deploy an uploaded static archive, and refresh
/// the registry/routes staging. Returns `LockContention` when the host is busy.
pub async fn deploy_static_upload(
    state: &AppState,
    app: &str,
    upload_path: &Path,
    tag: Option<&str>,
) -> Result<StaticDeployResult> {
    validate_name(app)?;
    let _guard = state.begin_mutation();
    let lock = acquire_lock(state.root(), LockType::Exclusive, 0)?;
    let config: HostConfig = state.load_config()?;
    let root = state.root().to_path_buf();
    let app_name = app.to_string();
    let source = upload_path.to_path_buf();
    let hint = tag.map(|t| t.to_string());
    let result = tokio::task::spawn_blocking(move || {
        StaticDeployer::deploy(&root, &app_name, &source, hint.as_deref(), &config, false)
    })
    .await
    .map_err(|e| HostctlError::io_error(format!("Deploy task failed: {}", e)))??;
    drop(lock);
    // Best-effort registry/routes staging refresh; deploy itself succeeded.
    if let Err(err) = sync_root(state.root(), false).await {
        tracing::warn!("post-deploy sync failed: {}", err);
    }
    Ok(result)
}
