//! Error types and exit codes for hostctl
//!
//! Exit codes per SPEC-07:
//! - 0: Success
//! - 1: General error (unexpected runtime/IO error)
//! - 2: Validation error (manifest schema or cross-manifest conflict)
//! - 3: Dependency conflict (cannot remove resource with active dependents)
//! - 4: Lock contention (failed to acquire flock within timeout)
//! - 5: Deploy rolled back (deployment failed; previous release restored)
//! - 6: Rollback failed (critical: deployment AND rollback failed)
//! - 7: Caddy reload failed (Caddy validation or reload failed)
//! - 8: Confirmation required (destructive command without --yes --confirm)

use std::fmt;
use thiserror::Error;

/// Main error type for hostctl operations
#[derive(Error, Debug)]
pub enum HostctlError {
    /// Exit code 1: General/unexpected runtime or IO error
    #[error("General error: {0}")]
    GeneralError(#[from] anyhow::Error),

    /// Exit code 2: Validation error (schema or cross-manifest conflict)
    #[error("Validation error: {0}")]
    ValidationError(String),

    /// Exit code 3: Dependency conflict
    #[error("Dependency conflict: {0}")]
    DependencyConflict(String),

    /// Exit code 4: Lock contention - failed to acquire flock within timeout
    #[error("Lock contention: {0}")]
    LockContention(String),

    /// Exit code 5: Deployment rolled back
    #[error("Deployment rolled back: {0}")]
    DeployRolledBack(String),

    /// Exit code 6: Rollback failed (critical)
    #[error("Rollback failed: {0}")]
    RollbackFailed(String),

    /// Exit code 7: Caddy reload failed
    #[error("Caddy reload failed: {0}")]
    CaddyReloadFailed(String),

    /// Exit code 8: Confirmation required for destructive operation
    #[error("Confirmation required: {0}")]
    ConfirmationRequired(String),

    // Wrapped errors for internal use
    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    JsonError(#[from] serde_json::Error),

    #[error("Path traversal attempt: {0}")]
    PathTraversal(String),

    #[error("Configuration error: {0}")]
    ConfigError(String),

    #[error("Schema validation error: {0}")]
    SchemaValidationError(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Already exists: {0}")]
    AlreadyExists(String),

    #[error("Invalid argument: {0}")]
    InvalidArgument(String),

    #[error("Operation cancelled")]
    Cancelled,

    #[error("Unsupported operation: {0}")]
    Unsupported(String),
}

impl HostctlError {
    /// Get the exit code for this error (per SPEC-07)
    pub fn exit_code(&self) -> i32 {
        match self {
            HostctlError::GeneralError(_) => 1,
            HostctlError::ValidationError(_) => 2,
            HostctlError::DependencyConflict(_) => 3,
            HostctlError::LockContention(_) => 4,
            HostctlError::DeployRolledBack(_) => 5,
            HostctlError::RollbackFailed(_) => 6,
            HostctlError::CaddyReloadFailed(_) => 7,
            HostctlError::ConfirmationRequired(_) => 8,
            // Internal errors map to general error
            HostctlError::IoError(_) => 1,
            HostctlError::JsonError(_) => 1,
            HostctlError::PathTraversal(_) => 2, // Validation error
            HostctlError::ConfigError(_) => 2,
            HostctlError::SchemaValidationError(_) => 2,
            HostctlError::NotFound(_) => 1,
            HostctlError::AlreadyExists(_) => 1,
            HostctlError::InvalidArgument(_) => 1,
            HostctlError::Cancelled => 1,
            HostctlError::Unsupported(_) => 1,
        }
    }

    /// Create an I/O error
    pub fn io_error(msg: impl Into<String>) -> Self {
        HostctlError::IoError(std::io::Error::new(
            std::io::ErrorKind::Other,
            msg.into(),
        ))
    }

    /// Create a validation error
    pub fn validation(msg: impl Into<String>) -> Self {
        HostctlError::ValidationError(msg.into())
    }

    /// Create a dependency conflict error
    pub fn dependency_conflict(msg: impl Into<String>) -> Self {
        HostctlError::DependencyConflict(msg.into())
    }

    /// Create a lock contention error
    pub fn lock_contention(msg: impl Into<String>) -> Self {
        HostctlError::LockContention(msg.into())
    }

    /// Create a deploy rolled back error
    pub fn deploy_rolled_back(msg: impl Into<String>) -> Self {
        HostctlError::DeployRolledBack(msg.into())
    }

    /// Create a rollback failed error
    pub fn rollback_failed(msg: impl Into<String>) -> Self {
        HostctlError::RollbackFailed(msg.into())
    }

    /// Create a caddy reload failed error
    pub fn caddy_reload_failed(msg: impl Into<String>) -> Self {
        HostctlError::CaddyReloadFailed(msg.into())
    }

    /// Create a confirmation required error
    pub fn confirmation_required(msg: impl Into<String>) -> Self {
        HostctlError::ConfirmationRequired(msg.into())
    }

    /// Create a config error
    pub fn config_error(msg: impl Into<String>) -> Self {
        HostctlError::ConfigError(msg.into())
    }

    /// Create a schema validation error
    pub fn schema_validation(msg: impl Into<String>) -> Self {
        HostctlError::SchemaValidationError(msg.into())
    }

    /// Create a path traversal error
    pub fn path_traversal(msg: impl Into<String>) -> Self {
        HostctlError::PathTraversal(msg.into())
    }

    /// Create a not found error
    pub fn not_found(msg: impl Into<String>) -> Self {
        HostctlError::NotFound(msg.into())
    }

    /// Create an already exists error
    pub fn already_exists(msg: impl Into<String>) -> Self {
        HostctlError::AlreadyExists(msg.into())
    }

    /// Create an invalid argument error
    pub fn invalid_argument(msg: impl Into<String>) -> Self {
        HostctlError::InvalidArgument(msg.into())
    }

    /// Create a JSON error
    pub fn json_error(e: serde_json::Error) -> Self {
        HostctlError::JsonError(e)
    }
}

/// Result type alias for hostctl operations
pub type Result<T> = std::result::Result<T, HostctlError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exit_codes() {
        assert_eq!(HostctlError::GeneralError(anyhow::anyhow!("test")).exit_code(), 1);
        assert_eq!(HostctlError::ValidationError("test".into()).exit_code(), 2);
        assert_eq!(HostctlError::DependencyConflict("test".into()).exit_code(), 3);
        assert_eq!(HostctlError::LockContention("test".into()).exit_code(), 4);
        assert_eq!(HostctlError::DeployRolledBack("test".into()).exit_code(), 5);
        assert_eq!(HostctlError::RollbackFailed("test".into()).exit_code(), 6);
        assert_eq!(HostctlError::CaddyReloadFailed("test".into()).exit_code(), 7);
        assert_eq!(HostctlError::ConfirmationRequired("test".into()).exit_code(), 8);
    }

    #[test]
    fn test_error_constructors() {
        let e = HostctlError::validation("invalid manifest");
        assert_eq!(e.exit_code(), 2);

        let e = HostctlError::lock_contention("timeout");
        assert_eq!(e.exit_code(), 4);

        let e = HostctlError::confirmation_required("drop database");
        assert_eq!(e.exit_code(), 8);
    }
}