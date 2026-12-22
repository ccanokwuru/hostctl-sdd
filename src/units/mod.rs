//! Unit module - Phase 2+
//!
//! Native systemd user unit renderers (containers, networks, volumes) that are
//! OCI runtime-agnostic: generated units invoke the configured runtime CLI
//! (`podman` or `docker`) with explicit argument arrays.

pub mod renderer;
