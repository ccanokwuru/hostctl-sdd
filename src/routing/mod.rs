//! Routing module — structured Caddy DSL compiler + safe Caddy adapter (Phase 3).

pub mod caddy;
pub mod compiler;
pub mod pipeline;

pub use caddy::{
    CaddyCli, MockCaddyCli, RealCaddyCli, CADDY_CONTAINER_NAME, CONTAINER_CADDYFILE_PATH,
    CONTAINER_STAGING_ROUTES_PATH,
};
pub use compiler::{upstream_for_service, RoutingGenerator};
pub use pipeline::{
    active_routes_path, apply_routes, backup_routes_path, compile_routes_from_root,
    staging_routes_path, validate_routes, write_staging, ACTIVE_ROUTES_FILENAME,
    BACKUP_ROUTES_FILENAME, STAGING_ROUTES_FILENAME,
};
