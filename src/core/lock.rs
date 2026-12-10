//! Advisory file locking using flock
//!
//! Implements CONST-11 (Concurrency Locking) using advisory flock on
//! `@runtime/locks/hostctl.lock` with configurable timeout.
//!
//! Uses nix crate for flock syscall on Linux.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir, SECRET_DIR_MODE};

#[cfg(target_os = "linux")]
use nix::fcntl::{flock, FlockArg};

/// Lock file path relative to HOSTCTL_ROOT
const LOCK_FILE_REL: &str = "@runtime/locks/hostctl.lock";

/// Default lock acquisition timeout in seconds
pub const DEFAULT_LOCK_TIMEOUT_SECS: u64 = 5;

/// Poll interval for lock acquisition
const LOCK_POLL_INTERVAL_MS: u64 = 100;

/// Type of lock to acquire
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockType {
    /// Exclusive lock (LOCK_EX) - for mutations
    Exclusive,
    /// Shared lock (LOCK_SH) - for reads
    Shared,
}

/// RAII guard for file lock - automatically releases on drop
pub struct LockGuard {
    file: File,
    path: PathBuf,
    lock_type: LockType,
}

impl LockGuard {
    /// Get the lock file path
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Get the lock type
    pub fn lock_type(&self) -> LockType {
        self.lock_type
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        // Release lock on drop (best effort)
        let _ = self.release();
    }
}

impl LockGuard {
    /// Explicitly release the lock
    pub fn release(mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            flock(&self.file, FlockArg::Unlock).map_err(|e| {
                HostctlError::io_error(format!("Failed to release flock: {}", e))
            })?;
        }
        // File is closed when dropped
        Ok(())
    }
}

/// Acquire a lock on the hostctl lock file.
///
/// # Arguments
/// * `root` - HOSTCTL_ROOT directory
/// * `lock_type` - Exclusive or Shared lock
/// * `timeout_secs` - Maximum time to wait for lock (0 = no wait)
///
/// # Returns
/// A LockGuard that holds the lock until dropped.
pub fn acquire_lock(root: &Path, lock_type: LockType, timeout_secs: u64) -> Result<LockGuard> {
    let lock_path = root.join(LOCK_FILE_REL);

    // Ensure lock directory exists with restrictive permissions
    if let Some(parent) = lock_path.parent() {
        ensure_dir(parent, SECRET_DIR_MODE)?;
    }

    // Open or create lock file
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|e| HostctlError::io_error(format!("Failed to open lock file: {}", e)))?;

    // Convert lock type to flock argument
    let flock_arg = match lock_type {
        LockType::Exclusive => FlockArg::LockExclusive,
        LockType::Shared => FlockArg::LockShared,
    };

    let start = Instant::now();
    let timeout = Duration::from_secs(timeout_secs);
    let poll_interval = Duration::from_millis(LOCK_POLL_INTERVAL_MS);

    #[cfg(target_os = "linux")]
    {
        loop {
            match flock(&file, flock_arg | FlockArg::LockNonblock) {
                Ok(()) => {
                    // Lock acquired successfully
                    return Ok(LockGuard {
                        file,
                        path: lock_path,
                        lock_type,
                    });
                }
                Err(nix::errno::Errno::EWOULDBLOCK) => {
                    // Lock not available, check timeout
                    if timeout_secs == 0 {
                        return Err(HostctlError::lock_contention(
                            "Lock not available (non-blocking)",
                        ));
                    }

                    if start.elapsed() >= timeout {
                        return Err(HostctlError::lock_contention(format!(
                            "Failed to acquire {} lock within {}s",
                            match lock_type {
                                LockType::Exclusive => "exclusive",
                                LockType::Shared => "shared",
                            },
                            timeout_secs
                        )));
                    }

                    // Wait and retry
                    std::thread::sleep(poll_interval);
                }
                Err(e) => {
                    return Err(HostctlError::io_error(format!("flock error: {}", e)));
                }
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        // On non-Linux, we simulate locking with a simple file-based approach
        // This is a fallback for development/testing on macOS/Windows
        // Note: This is NOT a real lock and should not be used in production
        eprintln!(
            "WARNING: File locking not fully supported on this platform. Using no-op lock."
        );
        Ok(LockGuard {
            file,
            path: lock_path,
            lock_type,
        })
    }
}

/// Try to acquire a lock without blocking.
/// Returns Ok(Some(guard)) if acquired, Ok(None) if not available, Err on error.
pub fn try_acquire_lock(root: &Path, lock_type: LockType) -> Result<Option<LockGuard>> {
    acquire_lock(root, lock_type, 0).map(Some).or_else(|e| {
        if matches!(e, HostctlError::LockContention(_)) {
            Ok(None)
        } else {
            Err(e)
        }
    })
}

/// Acquire an exclusive lock for mutating operations.
/// This is the main entry point for CLI commands that modify state.
pub fn acquire_exclusive_lock(root: &Path, timeout_secs: u64) -> Result<LockGuard> {
    acquire_lock(root, LockType::Exclusive, timeout_secs)
}

/// Acquire a shared lock for read-only operations.
pub fn acquire_shared_lock(root: &Path, timeout_secs: u64) -> Result<LockGuard> {
    acquire_lock(root, LockType::Shared, timeout_secs)
}

/// Lock manager that can hold multiple locks (for nested operations if needed)
/// Currently we only use a single global lock, but this provides extensibility.
pub struct LockManager {
    root: PathBuf,
    timeout_secs: u64,
}

impl LockManager {
    pub fn new(root: PathBuf, timeout_secs: u64) -> Self {
        Self { root, timeout_secs }
    }

    pub fn exclusive(&self) -> Result<LockGuard> {
        acquire_exclusive_lock(&self.root, self.timeout_secs)
    }

    pub fn shared(&self) -> Result<LockGuard> {
        acquire_shared_lock(&self.root, self.timeout_secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn test_acquire_exclusive_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        let guard = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard.lock_type(), LockType::Exclusive);
        drop(guard); // Release
    }

    #[test]
    fn test_acquire_shared_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        let guard = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard.lock_type(), LockType::Shared);
        drop(guard);
    }

    #[test]
    fn test_exclusive_blocks_exclusive() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire first exclusive lock
        let _guard1 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Try to acquire second exclusive lock with short timeout - should fail
        let result = acquire_exclusive_lock(root, 1);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().exit_code(), 4); // LockContention = exit code 4
    }

    #[test]
    fn test_shared_allows_shared() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire first shared lock
        let _guard1 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Second shared lock should succeed
        let guard2 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard2.lock_type(), LockType::Shared);
        drop(guard2);
    }

    #[test]
    fn test_exclusive_blocks_shared() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire exclusive lock
        let _guard1 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Shared lock should fail
        let result = acquire_shared_lock(root, 1);
        assert!(result.is_err());
    }

    #[test]
    fn test_shared_blocks_exclusive() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire shared lock
        let _guard1 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Exclusive lock should fail
        let result = acquire_exclusive_lock(root, 1);
        assert!(result.is_err());
    }

    #[test]
    fn test_lock_release_on_drop() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        {
            let _guard = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        } // Lock released here

        // Should be able to acquire again
        let guard2 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        drop(guard2);
    }

    #[test]
    fn test_try_acquire_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // First acquire should succeed
        let guard = try_acquire_lock(root, LockType::Exclusive).unwrap();
        assert!(guard.is_some());
        drop(guard.unwrap());

        // Second should succeed (after release)
        let guard = try_acquire_lock(root, LockType::Exclusive).unwrap();
        assert!(guard.is_some());
    }

    #[test]
    fn test_lock_manager() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();

        let manager = LockManager::new(root, DEFAULT_LOCK_TIMEOUT_SECS);

        let _guard = manager.exclusive().unwrap();
        let _guard = manager.shared().unwrap(); // After exclusive is dropped
    }
}