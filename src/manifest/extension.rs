//! Declarative extension manifest (`@extensions/<name>/extension.json`,
//! `extension.schema.json`, SPEC-13).
//!
//! Extensions are data-only service templates. They intentionally cannot
//! express commands, host mounts, scripts, or raw Caddy directives, so adding
//! an extension never widens hostctl's execution or routing safety boundary.

use std::collections::{HashMap, HashSet};

use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    reject_parent_dir, validate_domains, validate_headers, validate_memory_limit, validate_name,
    validate_network_name, AppConfig, AppType, HealthConfig, NetworkAttachment, ResourceLimits,
    WebServiceManifest, MANIFEST_SCHEMA_VERSION,
};

lazy_static! {
    static ref VERSION_RE: Regex =
        Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$").unwrap();
    static ref ENV_FILE_RE: Regex = Regex::new(r"^[a-zA-Z0-9._-]+$").unwrap();
}

/// Supported extension capability. v1 supports declarative service templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionKind {
    ServiceTemplate,
}

impl ExtensionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExtensionKind::ServiceTemplate => "service-template",
        }
    }
}

fn default_kind_description() -> String {
    String::new()
}

fn default_enabled() -> bool {
    true
}

fn default_protocol() -> String {
    "http".to_string()
}

fn default_true() -> bool {
    true
}

fn default_networks() -> Vec<String> {
    vec!["public-web".to_string()]
}

fn default_env_file() -> String {
    "deployment.env".to_string()
}

/// Service template payload provided by an extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionServiceTemplate {
    pub image: String,
    pub internal_port: u16,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub websocket: bool,
    #[serde(default = "default_true")]
    pub compression: bool,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_networks")]
    pub networks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceLimits>,
    #[serde(default = "default_env_file")]
    pub env_file: String,
}

/// Declarative extension manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    pub schema_version: u32,
    pub name: String,
    pub version: String,
    #[serde(default = "default_kind_description")]
    pub description: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub kind: ExtensionKind,
    pub service: ExtensionServiceTemplate,
}

impl ExtensionManifest {
    /// Validate the extension manifest without consulting other resources.
    pub fn validate_syntax(&self) -> Result<()> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported extension schemaVersion: {} (expected {})",
                self.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }
        validate_name(&self.name)?;

        if self.version.len() < 5
            || self.version.len() > 32
            || !VERSION_RE.is_match(&self.version)
        {
            return Err(HostctlError::validation(format!(
                "Invalid extension version '{}': expected MAJOR.MINOR.PATCH (optional -/+ suffix, max 32 chars)",
                self.version
            )));
        }
        if self.description.len() > 512 {
            return Err(HostctlError::validation(
                "Extension description must be at most 512 characters".to_string(),
            ));
        }

        let svc = &self.service;
        if svc.image.len() < 3 || svc.image.len() > 512 {
            return Err(HostctlError::validation(format!(
                "Invalid extension image '{}': length must be 3..=512",
                svc.image
            )));
        }
        if svc.internal_port == 0 {
            return Err(HostctlError::validation(
                "Extension service.internalPort must be 1..=65535".to_string(),
            ));
        }
        if svc.protocol != "http" {
            return Err(HostctlError::validation(
                "Extension service.protocol must be 'http'".to_string(),
            ));
        }
        validate_headers(&svc.headers)?;

        if svc.networks.is_empty() {
            return Err(HostctlError::validation(
                "Extension service must declare at least one network".to_string(),
            ));
        }
        let mut seen_networks = HashSet::new();
        for network in &svc.networks {
            validate_network_name(network)?;
            if !seen_networks.insert(network.clone()) {
                return Err(HostctlError::validation(format!(
                    "Duplicate network '{}' in extension service.networks",
                    network
                )));
            }
        }

        if let Some(health) = &svc.health {
            if !health.path.starts_with('/')
                || health.path.len() > 256
                || !health
                    .path
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '.' | '-'))
            {
                return Err(HostctlError::validation(format!(
                    "Invalid extension health path '{}'",
                    health.path
                )));
            }
            if !(5..=300).contains(&health.interval_secs) {
                return Err(HostctlError::validation(
                    "extension health.intervalSecs must be between 5 and 300".to_string(),
                ));
            }
            if !(1..=60).contains(&health.timeout_secs) {
                return Err(HostctlError::validation(
                    "extension health.timeoutSecs must be between 1 and 60".to_string(),
                ));
            }
            if !(10..=600).contains(&health.startup_timeout_secs) {
                return Err(HostctlError::validation(
                    "extension health.startupTimeoutSecs must be between 10 and 600".to_string(),
                ));
            }
        }

        if let Some(res) = &svc.resources {
            validate_memory_limit(&res.memory)?;
            if !(0.05..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "Extension CPUs must be between 0.05 and 4.0".to_string(),
                ));
            }
        }

        if !ENV_FILE_RE.is_match(&svc.env_file)
            || svc.env_file == ".."
            || svc.env_file.contains("..")
        {
            return Err(HostctlError::validation(format!(
                "Invalid extension envFile '{}': must be a relative filename",
                svc.env_file
            )));
        }
        reject_parent_dir(&svc.env_file, "envFile")?;
        Ok(())
    }

    /// Materialize a standard `WebServiceManifest` from this template.
    ///
    /// The resulting manifest still passes through normal validation, conflict
    /// checks, unit rendering, and Caddy compilation.
    pub fn to_service_manifest(
        &self,
        app_name: &str,
        domains: Vec<String>,
        image_override: Option<&str>,
    ) -> Result<WebServiceManifest> {
        self.validate_syntax()?;
        validate_domains(&domains, true)?;

        let manifest = WebServiceManifest {
            base: AppConfig {
                schema_version: MANIFEST_SCHEMA_VERSION,
                name: app_name.to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains,
            image: image_override
                .unwrap_or(self.service.image.as_str())
                .to_string(),
            internal_port: self.service.internal_port,
            protocol: self.service.protocol.clone(),
            websocket: self.service.websocket,
            compression: self.service.compression,
            headers: self.service.headers.clone(),
            networks: self
                .service
                .networks
                .iter()
                .map(|name| NetworkAttachment {
                    name: name.clone(),
                    alias: None,
                })
                .collect(),
            database: None,
            health: self.service.health.clone(),
            resources: self.service.resources.clone(),
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: self.service.env_file.clone(),
        };
        manifest.validate_syntax()?;
        Ok(manifest)
    }
}
