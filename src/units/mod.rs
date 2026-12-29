//! Runtime-agnostic systemd unit renderer - Phase 2+.
//!
//! Renders native systemd `.service` units (managed header + content hash)
//! parameterized by the configured OCI runtime (`podman` or `docker`).
//! No Podman-specific Quadlet syntax is emitted.

pub mod renderer;

/// Placeholder retained for backwards compatibility.
pub fn placeholder() {
    println!("Units module - Phase 2");
}
