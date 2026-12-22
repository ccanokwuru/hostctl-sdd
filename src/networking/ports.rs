//! Optional host-port allocation state (`@runtime/ports.json`,
//! `ports.schema.json`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{read_file_string, write_atomic};
use crate::manifest::validate_name;

/// Default host-port allocation range.
pub const HOST_PORT_RANGE_START: u16 = 31_000;
/// Default host-port allocation range end.
pub const HOST_PORT_RANGE_END: u16 = 31_999;
/// Ports that must never be handed out by the allocator.
pub const RESERVED_HOST_PORTS: &[u16] = &[22, 80, 443, 3306, 5432, 9090];

/// Optional host-port allocations (SPEC-05.R7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PortAllocations {
    pub schema_version: u32,
    pub range_start: u16,
    pub range_end: u16,
    #[serde(default)]
    pub reserved: Vec<u16>,
    #[serde(default)]
    pub allocations: BTreeMap<String, u16>,
}

impl Default for PortAllocations {
    fn default() -> Self {
        Self {
            schema_version: 1,
            range_start: HOST_PORT_RANGE_START,
            range_end: HOST_PORT_RANGE_END,
            reserved: RESERVED_HOST_PORTS.to_vec(),
            allocations: BTreeMap::new(),
        }
    }
}

impl PortAllocations {
    /// Validate the port allocation state against `ports.schema.json`.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(HostctlError::validation(format!(
                "Unsupported ports.json schemaVersion: {} (expected 1)",
                self.schema_version
            )));
        }
        if self.range_start < 1024 || self.range_end < 1024 {
            return Err(HostctlError::validation(
                "Port allocation range bounds must be >= 1024".to_string(),
            ));
        }
        if self.range_start > self.range_end {
            return Err(HostctlError::validation(
                "Port allocation rangeStart must be <= rangeEnd".to_string(),
            ));
        }

        let mut seen_reserved = HashSet::new();
        for port in &self.reserved {
            if *port == 0 {
                return Err(HostctlError::validation(
                    "Reserved ports must be 1..=65535".to_string(),
                ));
            }
            if !seen_reserved.insert(*port) {
                return Err(HostctlError::validation(format!(
                    "Duplicate reserved port {}",
                    port
                )));
            }
        }

        for (name, port) in &self.allocations {
            validate_name(name)?;
            if *port < 1024 {
                return Err(HostctlError::validation(format!(
                    "Allocated port {} for '{}' must be >= 1024",
                    port, name
                )));
            }
        }
        Ok(())
    }
}

/// Path to `@runtime/ports.json`.
pub fn ports_path(root: &Path) -> PathBuf {
    root.join("@runtime/ports.json")
}

/// Load `@runtime/ports.json` if present, validating its contents.
pub fn load_ports(root: &Path) -> Result<Option<PortAllocations>> {
    let path = ports_path(root);
    if !path.exists() {
        return Ok(None);
    }
    let content = read_file_string(root, Path::new("@runtime/ports.json"))?;
    let ports: PortAllocations = serde_json::from_str(&content)
        .map_err(|e| HostctlError::validation(format!("Failed to parse ports.json: {}", e)))?;
    ports.validate()?;
    Ok(Some(ports))
}

/// Atomically persist `@runtime/ports.json`.
pub fn save_ports(root: &Path, ports: &PortAllocations) -> Result<()> {
    ports.validate()?;
    let content = serde_json::to_vec_pretty(ports)
        .map_err(|e| HostctlError::validation(format!("Failed to serialize ports.json: {}", e)))?;
    write_atomic(&ports_path(root), &content)
}

impl PortAllocations {
    /// Return the set of ports that must never be allocated (reserved ports).
    pub fn reserved_set(&self) -> HashSet<u16> {
        let mut set: HashSet<u16> = self.reserved.iter().copied().collect();
        set
    }

    /// Check whether a port is within the allocatable range and not reserved.
    pub fn is_allocatable(&self, port: u16) -> bool {
        port >= self.range_start
            && port <= self.range_end
            && !self.reserved_set().contains(&port)
    }

    /// Allocate a host port for `service`.
    ///
    /// If `preferred` is `Some(port)` and it's free, use it. Otherwise scan the
    /// range from `range_start` upward for the first unused, non-reserved port.
    /// Returns the allocated port. Persists to `@runtime/ports.json` if `root`
    /// is provided.
    pub fn allocate(
        &mut self,
        root: Option<&Path>,
        service: &str,
        preferred: Option<u16>,
    ) -> Result<u16> {
        validate_name(service)?;

        // Reuse an existing stable allocation (SPEC-05.R8).
        if let Some(existing) = self.allocations.get(service) {
            return Ok(*existing);
        }

        // Try preferred port first.
        if let Some(pref) = preferred {
            if self.is_allocatable(pref) && !self.allocations.values().any(|&p| p == pref) {
                self.allocations.insert(service.to_string(), pref);
                if let Some(r) = root {
                    save_ports(r, self)?;
                }
                return Ok(pref);
            }
            return Err(HostctlError::validation(format!(
                "Preferred port {pref} is not available for service '{service}'"
            )));
        }

        // Scan range for first free port.
        for port in self.range_start..=self.range_end {
            if self.is_allocatable(port)
                && !self.allocations.values().any(|&p| p == port)
            {
                self.allocations.insert(service.to_string(), port);
                if let Some(r) = root {
                    save_ports(r, self)?;
                }
                return Ok(port);
            }
        }

        Err(HostctlError::validation(format!(
            "No free host port in range {}..={} for service '{service}'",
            self.range_start, self.range_end
        )))
    }

    /// Release the port allocated to `service`, if any. Persists if `root` is
    /// provided. Idempotent: releasing an unknown service is a no-op.
    pub fn release(&mut self, root: Option<&Path>, service: &str) -> Result<()> {
        self.allocations.remove(service);
        if let Some(r) = root {
            save_ports(r, self)?;
        }
        Ok(())
    }
}
