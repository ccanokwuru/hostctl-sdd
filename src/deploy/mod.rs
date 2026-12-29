//! Deploy module — static release deployment, rollback, and archive safety.

pub mod archive;
pub mod static_deploy;

pub use archive::{
    copy_source_dir, detect_archive_kind, extract_archive, validate_archive_rel_path,
    validate_symlink_target, validate_upload_size, ArchiveKind,
};
pub use static_deploy::{
    resolve_current_release, static_release_dir, validate_static_app, StaticDeployResult,
    StaticDeployer, StaticRollbackResult,
};
