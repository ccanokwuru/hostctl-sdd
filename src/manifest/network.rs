//! Named network manifest (`@networks/<name>.json`, `network.schema.json`).

use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{validate_network_name, MANIFEST_SCHEMA_VERSION};

/// Named network manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkManifest {
    pub schema_version: u32,
    pub name: String,
    pub driver: String,
    pub internal: bool,
    pub enabled: bool,
}

impl NetworkManifest {
    /// Validate the network manifest (SPEC-05.R2, SPEC-01.R20).
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }

        validate_network_name(&self.name)?;

        if self.driver != "bridge" {
            return Err(HostctlError::validation(format!(
                "Unsupported network driver '{}': only 'bridge' is supported",
                self.driver
            )));
        }

        Ok(())
    }
}
