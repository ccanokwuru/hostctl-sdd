//! Mail server manifest (`@infrastructure/mail/<name>/app.json`,
//! `mail-server.schema.json`, SPEC-12).

use std::collections::HashSet;
use std::net::IpAddr;

use ipnet::IpNet;
use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    reject_parent_dir, validate_domain, validate_memory_limit, validate_name, validate_network_name,
    AppConfig, AppType, ResourceLimits, MANIFEST_SCHEMA_VERSION,
};

lazy_static! {
    static ref ENV_FILE_RE: Regex = Regex::new(r"^[a-zA-Z0-9._-]+$").unwrap();
}

/// Fixed host ports published by UwUMail.
pub const MAIL_FIXED_PORTS: &[u16] = &[25, 465, 587, 993];
/// ManageSieve host port published when enabled.
pub const MAIL_MANAGESIEVE_PORT: u16 = 4190;

fn default_image() -> String {
    "ghcr.io/minifyx/uwumail-server:latest".to_string()
}

fn default_proxy_port() -> u16 {
    8080
}

fn default_networks() -> Vec<String> {
    vec!["public-web".to_string()]
}

fn default_managesieve() -> bool {
    true
}

fn default_tls_mode() -> MailTlsMode {
    MailTlsMode::Acme
}

fn default_env_file() -> String {
    "deployment.env".to_string()
}

pub(crate) fn default_mail_memory() -> String {
    "512m".to_string()
}

pub(crate) fn default_mail_cpus() -> f32 {
    0.5
}

/// Supported mail server engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailEngine {
    UwuMail,
}

impl MailEngine {
    pub fn as_str(&self) -> &'static str {
        match self {
            MailEngine::UwuMail => "uwumail",
        }
    }
}

/// TLS mode passed to UwUMail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MailTlsMode {
    Acme,
    SelfSigned,
}

impl MailTlsMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            MailTlsMode::Acme => "acme",
            MailTlsMode::SelfSigned => "self-signed",
        }
    }
}

/// Mail server manifest (app.json in @infrastructure/mail/<name>/).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailServerManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    pub engine: MailEngine,

    /// Public server hostname (web/JMAP/certificate).
    pub hostname: String,

    /// Hosted mail domains (routing + DNS guidance).
    pub domains: Vec<String>,

    #[serde(default = "default_image")]
    pub image: String,

    #[serde(default = "default_proxy_port")]
    pub proxy_port: u16,

    #[serde(default = "default_networks")]
    pub networks: Vec<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceLimits>,

    #[serde(default = "default_managesieve")]
    pub managesieve: bool,

    #[serde(default = "default_tls_mode")]
    pub tls_mode: MailTlsMode,

    #[serde(default)]
    pub trusted_proxies: Vec<String>,

    #[serde(default = "default_env_file")]
    pub env_file: String,
}

impl MailServerManifest {
    /// Effective memory limit (manifest value or mail default 512m).
    pub fn memory(&self) -> String {
        self.resources
            .as_ref()
            .map(|r| r.memory.clone())
            .unwrap_or_else(default_mail_memory)
    }

    /// Effective CPU limit (manifest value or mail default 0.5).
    pub fn cpus(&self) -> f32 {
        self.resources.as_ref().map(|r| r.cpus).unwrap_or_else(default_mail_cpus)
    }

    /// All public names routed by Caddy for this server (hostname + per-domain
    /// MTA-STS/autoconfig/autodiscover), sorted deterministically.
    pub fn route_hostnames(&self) -> Vec<String> {
        let mut names = vec![self.hostname.to_ascii_lowercase()];
        for domain in &self.domains {
            let lower = domain.to_ascii_lowercase();
            for prefix in ["mta-sts", "autoconfig", "autodiscover"] {
                names.push(format!("{prefix}.{lower}"));
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Validate fields without cross-manifest references.
    pub fn validate_syntax(&self) -> Result<()> {
        if self.base.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.base.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }

        validate_name(&self.base.name)?;

        if !matches!(self.base.app_type, AppType::Mail) {
            return Err(HostctlError::validation(
                "Mail server manifest must have type 'mail'".to_string(),
            ));
        }

        validate_domain(&self.hostname)?;
        if self.hostname.starts_with("*.") {
            return Err(HostctlError::validation(
                "Mail server hostname must not be a wildcard domain".to_string(),
            ));
        }

        if self.domains.is_empty() {
            return Err(HostctlError::validation(
                "Mail server must declare at least one hosted domain".to_string(),
            ));
        }
        let mut seen_domains = HashSet::new();
        for domain in &self.domains {
            validate_domain(domain)?;
            if domain.starts_with("*.") {
                return Err(HostctlError::validation(format!(
                    "Mail domain '{}' must not be a wildcard domain",
                    domain
                )));
            }
            let lower = domain.to_ascii_lowercase();
            if lower == self.hostname.to_ascii_lowercase() {
                return Err(HostctlError::validation(format!(
                    "Mail server hostname '{}' must not also be listed in domains",
                    self.hostname
                )));
            }
            if !seen_domains.insert(lower) {
                return Err(HostctlError::validation(format!(
                    "Duplicate domain '{}' in domains",
                    domain
                )));
            }
        }

        // Derived Caddy hostnames must be unique relative to the server hostname.
        let mut route_names = HashSet::new();
        route_names.insert(self.hostname.to_ascii_lowercase());
        for domain in &self.domains {
            let lower = domain.to_ascii_lowercase();
            for prefix in ["mta-sts", "autoconfig", "autodiscover"] {
                let name = format!("{prefix}.{lower}");
                if !route_names.insert(name.clone()) {
                    return Err(HostctlError::validation(format!(
                        "Derived mail route hostname '{}' collides with another route hostname",
                        name
                    )));
                }
            }
        }

        if self.image.len() < 3 || self.image.len() > 512 {
            return Err(HostctlError::validation(format!(
                "Invalid mail image '{}': length must be 3..=512",
                self.image
            )));
        }

        if self.proxy_port == 0
            || MAIL_FIXED_PORTS.contains(&self.proxy_port)
            || self.proxy_port == MAIL_MANAGESIEVE_PORT
        {
            return Err(HostctlError::validation(format!(
                "Invalid proxyPort {}: must not be 0 or a fixed mail port (25, 465, 587, 993, 4190)",
                self.proxy_port
            )));
        }

        if self.networks.is_empty() {
            return Err(HostctlError::validation(
                "Mail server must declare at least one network".to_string(),
            ));
        }
        let mut seen_networks = HashSet::new();
        for network in &self.networks {
            validate_network_name(network)?;
            if !seen_networks.insert(network.clone()) {
                return Err(HostctlError::validation(format!(
                    "Duplicate network '{}' in networks",
                    network
                )));
            }
        }

        if let Some(res) = &self.resources {
            validate_memory_limit(&res.memory)?;
            if !(0.05..=4.0).contains(&res.cpus) {
                return Err(HostctlError::validation(
                    "CPUs must be between 0.05 and 4.0".to_string(),
                ));
            }
        }

        let mut seen_proxies = HashSet::new();
        for proxy in &self.trusted_proxies {
            if proxy.len() < 2 || proxy.len() > 64 {
                return Err(HostctlError::validation(format!(
                    "Invalid trustedProxies entry '{}': must be 2..=64 chars",
                    proxy
                )));
            }
            let valid = proxy.parse::<IpAddr>().is_ok() || proxy.parse::<IpNet>().is_ok();
            if !valid {
                return Err(HostctlError::validation(format!(
                    "Invalid trustedProxies entry '{}': must be an IP address or CIDR, not a hostname",
                    proxy
                )));
            }
            if !seen_proxies.insert(proxy.clone()) {
                return Err(HostctlError::validation(format!(
                    "Duplicate trustedProxies entry '{}'",
                    proxy
                )));
            }
        }

        if !ENV_FILE_RE.is_match(&self.env_file)
            || self.env_file == ".."
            || self.env_file.contains("..")
        {
            return Err(HostctlError::validation(format!(
                "Invalid envFile '{}': must be a relative filename in the mail server directory",
                self.env_file
            )));
        }
        reject_parent_dir(&self.env_file, "envFile")?;

        Ok(())
    }

    /// Validate references against existing networks.
    pub fn validate(&self, existing_networks: &[String]) -> Result<()> {
        self.validate_syntax()?;
        for network in &self.networks {
            if !existing_networks.contains(network) {
                return Err(HostctlError::validation(format!(
                    "Unknown network: {}",
                    network
                )));
            }
        }
        Ok(())
    }
}
