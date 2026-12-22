//! Networking module: named networks and optional host-port allocation.
//!
//! Phase 1 provides the `ports.json` schema model and loader; network runtime
//! reconciliation and the allocator are implemented in Phase 2.

pub mod ports;
