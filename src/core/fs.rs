//! Atomic file operations and path traversal protection
//!
//! Implements CONST-11 (Atomic Writes & Concurrency Locking) and SPEC-01.R2
//! (path traversal guards).

#[cfg(unix)]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use uuid::Uuid;

/// Default file permissions for regular files (0644)
pub const DEFAULT_FILE_MODE: u32 = 0o644;
/// Secret file permissions (0600) - CONST-12
pub const SECRET_FILE_MODE: u32 = 0o600;
/// Directory permissions (0750)
pub const DEFAULT_DIR_MODE: u32 = 0o750;
/// Secret directory permissions (0700)
pub const SECRET_DIR_MODE: u32 = 0o700;

/// Validate that a target path is within the allowed root directory.
/// Rejects path traversal attempts (.., symlinks escaping root).
/// Per SPEC-01.R2 and CONST-05.
pub fn validate_path_within_root(root: &Path, target: &Path) -> Result<PathBuf> {
    let root_canonical = root
        .canonicalize()
        .map_err(|e| HostctlError::io_error(format!("Failed to canonicalize root: {}", e)))?;

    let target_canonical = canonicalize_lenient(target).map_err(|e| {
        HostctlError::io_error(format!("Failed to canonicalize target: {}", e))
    })?;

    // Check if target starts with root
    if !target_canonical.starts_with(&root_canonical) {
        return Err(HostctlError::path_traversal(format!(
            "Path '{}' escapes root '{}'",
            target.display(),
            root.display()
        )));
    }

    Ok(target_canonical)
}

/// Canonicalize a path that may not exist yet by canonicalizing the nearest
/// existing ancestor and appending the remaining components lexically.
fn canonicalize_lenient(path: &Path) -> std::io::Result<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }

    let mut ancestor = path;
    let mut remaining: Vec<std::ffi::OsString> = Vec::new();

    while !ancestor.exists() {
        match ancestor.file_name() {
            Some(name) => remaining.push(name.to_os_string()),
            None => break,
        }
        match ancestor.parent() {
            Some(parent) => ancestor = parent,
            None => break,
        }
    }

    let mut canonical = ancestor.canonicalize()?;
    for component in remaining.iter().rev() {
        canonical.push(component);
    }
    Ok(canonical)
}

/// Validate a relative path doesn't contain traversal components.
/// Used before joining with root.
pub fn validate_relative_path(rel_path: &Path) -> Result<()> {
    for component in rel_path.components() {
        match component {
            std::path::Component::ParentDir => {
                return Err(HostctlError::path_traversal(
                    "Path contains '..' traversal component".to_string(),
                ));
            }
            std::path::Component::RootDir => {
                return Err(HostctlError::path_traversal(
                    "Path contains absolute root component".to_string(),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Safely join root with a relative path, validating both.
pub fn safe_join(root: &Path, rel_path: &Path) -> Result<PathBuf> {
    validate_relative_path(rel_path)?;
    let joined = root.join(rel_path);
    validate_path_within_root(root, &joined)
}

/// Ensure a directory exists with specified permissions.
/// Creates parent directories as needed.
pub fn ensure_dir(path: &Path, mode: u32) -> Result<()> {
    if path.exists() {
        // Verify it's a directory
        if !path.is_dir() {
            return Err(HostctlError::invalid_argument(format!(
                "Path exists but is not a directory: {}",
                path.display()
            )));
        }
        return Ok(());
    }

    fs::create_dir_all(path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to create directory {}: {}",
            path.display(),
            e
        ))
    })?;

    #[cfg(not(unix))]
    let _ = mode;

    // Set permissions (best effort, may be affected by umask)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(mode);
        fs::set_permissions(path, perms).ok();
    }

    Ok(())
}

/// Ensure directory exists with default permissions (0750).
pub fn ensure_dir_default(path: &Path) -> Result<()> {
    ensure_dir(path, DEFAULT_DIR_MODE)
}

/// Ensure secret directory exists with restrictive permissions (0700).
pub fn ensure_secret_dir(path: &Path) -> Result<()> {
    ensure_dir(path, SECRET_DIR_MODE)
}

/// Atomically write content to a file using temp-file + fsync + rename.
/// This ensures durability and atomicity per CONST-11.
///
/// The temp file is created in the same directory as the target to ensure
/// atomic rename works (same filesystem).
pub fn write_atomic(path: &Path, content: &[u8]) -> Result<()> {
    write_atomic_with_mode(path, content, DEFAULT_FILE_MODE)
}

/// Atomically write content to a file with specific permissions.
/// Used for secret files (0600) per CONST-12.
pub fn write_secret(path: &Path, content: &[u8]) -> Result<()> {
    write_atomic_with_mode(path, content, SECRET_FILE_MODE)
}

/// Internal implementation for atomic write with custom mode.
fn write_atomic_with_mode(path: &Path, content: &[u8], mode: u32) -> Result<()> {
    // Ensure parent directory exists
    if let Some(parent) = path.parent() {
        ensure_dir_default(parent)?;
    }

    // Create temp file in the same directory
    let temp_name = format!(".tmp.{}.{}", Uuid::new_v4(), path.file_name().unwrap().to_string_lossy());
    let temp_path = path.parent().unwrap_or(Path::new(".")).join(temp_name);

    // Write to temp file
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    {
        let _ = mode; // Permissions are only applied on Unix.
    }
    let mut temp_file = opts.open(&temp_path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to create temp file {}: {}",
            temp_path.display(),
            e
        ))
    })?;

    temp_file
        .write_all(content)
        .map_err(|e| HostctlError::io_error(format!("Failed to write temp file: {}", e)))?;

    // fsync the file to ensure data is on disk
    temp_file
        .sync_all()
        .map_err(|e| HostctlError::io_error(format!("Failed to fsync temp file: {}", e)))?;

    // fsync the parent directory to ensure directory entry is durable.
    // Opening a directory as a File is only supported on Unix.
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let dir_file = File::open(parent).map_err(|e| {
            HostctlError::io_error(format!("Failed to open parent directory: {}", e))
        })?;
        dir_file
            .sync_all()
            .map_err(|e| HostctlError::io_error(format!("Failed to fsync parent directory: {}", e)))?;
    }

    // Atomic rename
    replace_file(&temp_path, path).map_err(|e| {
        // Try to clean up temp file on failure
        let _ = fs::remove_file(&temp_path);
        HostctlError::io_error(format!("Failed to rename temp file to target: {}", e))
    })?;

    Ok(())
}

/// Rename `src` over `dst`, replacing it atomically where the platform allows.
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // std::fs::rename does not replace an existing destination on Windows.
        if let Ok(meta) = fs::symlink_metadata(dst) {
            let file_type = meta.file_type();
            if file_type.is_symlink() {
                if fs::remove_file(dst).is_err() {
                    let _ = fs::remove_dir(dst);
                }
            } else if file_type.is_dir() {
                let _ = fs::remove_dir_all(dst);
            } else {
                let _ = fs::remove_file(dst);
            }
        }
    }
    fs::rename(src, dst)
}

/// Atomically rename `src` over `dst`, replacing any existing destination.
/// Used by the Caddy routing pipeline to swap `routes.caddy.tmp` into place.
pub fn rename_replace(src: &Path, dst: &Path) -> Result<()> {
    replace_file(src, dst).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to rename {} -> {}: {}",
            src.display(),
            dst.display(),
            e
        ))
    })
}

/// Read a file with path traversal validation.
pub fn read_file(root: &Path, rel_path: &Path) -> Result<Vec<u8>> {
    let target = safe_join(root, rel_path)?;
    fs::read(&target).map_err(|e| {
        HostctlError::io_error(format!("Failed to read file {}: {}", target.display(), e))
    })
}

/// Read a file as UTF-8 string with path traversal validation.
pub fn read_file_string(root: &Path, rel_path: &Path) -> Result<String> {
    let bytes = read_file(root, rel_path)?;
    String::from_utf8(bytes).map_err(|e| HostctlError::io_error(format!("Invalid UTF-8: {}", e)))
}

/// Atomically create a symlink (for current -> releases/...).
/// Creates temp symlink then renames.
pub fn atomic_symlink(target: &Path, link: &Path) -> Result<()> {
    if let Some(parent) = link.parent() {
        ensure_dir_default(parent)?;
    }

    let temp_name = format!(".tmp.{}.symlink", Uuid::new_v4());
    let temp_path = link.parent().unwrap_or(Path::new(".")).join(temp_name);

    // Create temp symlink
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, &temp_path).map_err(|e| {
            HostctlError::io_error(format!("Failed to create temp symlink: {}", e))
        })?;
    }
    #[cfg(windows)]
    {
        // Symlink creation requires privileges/Developer Mode on Windows.
        // Resolve relative targets against the link's parent and fall back to
        // copying so directory flip tests work on unprivileged accounts too.
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            link.parent().unwrap_or(Path::new(".")).join(target)
        };
        let is_dir = fs::symlink_metadata(&resolved)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        let linked = if is_dir {
            std::os::windows::fs::symlink_dir(&resolved, &temp_path).is_ok()
        } else {
            std::os::windows::fs::symlink_file(&resolved, &temp_path).is_ok()
        };
        if !linked {
            let _ = fs::remove_file(&temp_path);
            let _ = fs::remove_dir_all(&temp_path);
            if is_dir {
                copy_dir_recursive(&resolved, &temp_path).map_err(|e| {
                    HostctlError::io_error(format!("Failed to copy link target directory: {}", e))
                })?;
            } else if resolved.is_file() {
                std::fs::copy(&resolved, &temp_path).map_err(|e| {
                    HostctlError::io_error(format!("Failed to copy link target: {}", e))
                })?;
            } else {
                return Err(HostctlError::io_error(
                    "Failed to create temp symlink: privilege not held",
                ));
            }
        }
    }

    // Atomic rename
    replace_file(&temp_path, link).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        HostctlError::io_error(format!("Failed to rename temp symlink: {}", e))
    })?;

    Ok(())
}

#[cfg(windows)]
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Remove a file if it exists (idempotent).
pub fn remove_file_if_exists(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).map_err(|e| {
            HostctlError::io_error(format!("Failed to remove file {}: {}", path.display(), e))
        })?;
    }
    Ok(())
}

/// Remove a directory if it exists and is empty (idempotent).
pub fn remove_dir_if_empty(path: &Path) -> Result<()> {
    if path.exists() && path.is_dir() {
        fs::remove_dir(path).map_err(|e| {
            HostctlError::io_error(format!("Failed to remove directory {}: {}", path.display(), e))
        })?;
    }
    Ok(())
}

/// Recursively remove a directory and all contents (use with caution!).
pub fn remove_dir_all(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(|e| {
            HostctlError::io_error(format!("Failed to remove directory {}: {}", path.display(), e))
        })?;
    }
    Ok(())
}

/// Copy a file atomically (write to temp then rename).
pub fn copy_atomic(src: &Path, dst: &Path) -> Result<()> {
    let content = fs::read(src).map_err(|e| {
        HostctlError::io_error(format!("Failed to read source file {}: {}", src.display(), e))
    })?;
    write_atomic(dst, &content)
}

/// Get file size in bytes.
pub fn file_size(path: &Path) -> Result<u64> {
    let meta = fs::metadata(path).map_err(|e| {
        HostctlError::io_error(format!("Failed to get metadata for {}: {}", path.display(), e))
    })?;
    Ok(meta.len())
}

/// Check if path exists and is a file.
pub fn is_file(path: &Path) -> bool {
    path.exists() && path.is_file()
}

/// Check if path exists and is a directory.
pub fn is_dir(path: &Path) -> bool {
    path.exists() && path.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_validate_path_within_root() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Valid path within root
        let valid = root.join("subdir/file.txt");
        fs::create_dir_all(root.join("subdir")).unwrap();
        fs::write(&valid, b"test").unwrap();
        assert!(validate_path_within_root(root, &valid).is_ok());

        // Path outside root
        let outside = TempDir::new().unwrap();
        assert!(validate_path_within_root(root, outside.path()).is_err());
    }

    #[test]
    fn test_validate_relative_path() {
        assert!(validate_relative_path(Path::new("subdir/file.txt")).is_ok());
        assert!(validate_relative_path(Path::new("../etc/passwd")).is_err());
        assert!(validate_relative_path(Path::new("/absolute")).is_err());
        assert!(validate_relative_path(Path::new("subdir/../../etc")).is_err());
    }

    #[test]
    fn test_safe_join() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        assert!(safe_join(root, Path::new("subdir/file.txt")).is_ok());
        assert!(safe_join(root, Path::new("../etc/passwd")).is_err());
    }

    #[test]
    fn test_write_atomic() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.txt");

        write_atomic(&file, b"hello world").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"hello world");

        // Overwrite atomically
        write_atomic(&file, b"new content").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new content");
    }

    #[test]
    fn test_write_secret_permissions() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("secret.env");

        write_secret(&file, b"SECRET=value").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::metadata(&file).unwrap().permissions();
            assert_eq!(perms.mode() & 0o777, SECRET_FILE_MODE);
        }
    }

    #[test]
    fn test_atomic_symlink() {
        let temp = TempDir::new().unwrap();
        let target = temp.path().join("target.txt");
        let link = temp.path().join("current");

        fs::write(&target, b"target content").unwrap();
        atomic_symlink(&target, &link).unwrap();

        assert!(link.exists());
        #[cfg(unix)]
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert_eq!(fs::read(&link).unwrap(), b"target content");
    }

    #[test]
    fn test_ensure_dir() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().join("nested/deep/dir");

        ensure_dir(&dir, DEFAULT_DIR_MODE).unwrap();
        assert!(dir.is_dir());

        // Idempotent
        ensure_dir(&dir, DEFAULT_DIR_MODE).unwrap();
    }
}