//! Discovery module: manifest scanning and cross-manifest conflict validation.
//!
//! Implements the scan algorithm in `SPEC-02` and the conflict rules
//! `SPEC-02.R4..R9`.

pub mod conflict;
pub mod scanner;

use std::path::Path;

use crate::core::errors::Result;
use crate::networking::ports::{load_ports, PortAllocations};

pub use conflict::validate_conflicts;
pub use scanner::{scan, DiscoveredManifests, DiscoveryManager};

/// Scan manifests, load optional `@runtime/ports.json`, and run all
/// cross-manifest conflict checks. Never writes to disk.
pub fn discover_and_validate(
    root: &Path,
) -> Result<(DiscoveredManifests, Option<PortAllocations>)> {
    let discovered = DiscoveryManager::scan(root)?;
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())?;
    Ok((discovered, ports))
}

#[cfg(test)]
mod tests;
