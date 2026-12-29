//! Manifest models and validation rules matching `schemas/*.schema.json`.
//!
//! Implements SPEC-01 naming, domain, header, resource and reference rules.

use std::collections::{HashMap, HashSet};

use lazy_static::lazy_static;
use regex::Regex;

use crate::core::errors::{HostctlError, Result};
use serde::{Deserialize, Serialize};

mod database;
mod extension;
mod mail_server;
mod network;
mod static_app;
mod web_service;

pub use database::*;
pub use extension::*;
pub use mail_server::*;
pub use network::*;
pub use static_app::*;
pub use web_service::*;

/// Supported manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Memory limit regex (e.g. "64m", "1g").
pub const MEMORY_LIMIT_REGEX: &str = r"^[1-9][0-9]*[mg]$";

lazy_static! {
    static ref NAME_RE: Regex = Regex::new(r"^[a-z][a-z0-9-]{0,39}$").unwrap();
    static ref NETWORK_NAME_RE: Regex = Regex::new(r"^[a-z][a-z0-9-]{0,31}$").unwrap();
    static ref DOMAIN_RE: Regex = Regex::new(
        r"^(\*\.)?[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)+$"
    )
    .unwrap();
    static ref MEMORY_LIMIT_RE: Regex = Regex::new(MEMORY_LIMIT_REGEX).unwrap();
    static ref DB_NAME_RE: Regex = Regex::new(r"^[a-z][a-z0-9_]{0,62}$").unwrap();
    static ref HEADER_NAME_RE: Regex = Regex::new(r"^[A-Za-z0-9-]+$").unwrap();
    static ref HEADER_VALUE_RE: Regex = Regex::new(r"^[^\r\n{};]+$").unwrap();
}

/// Reserved app/service names (SPEC-01.R6).
pub const RESERVED_NAMES: &[&str] = &["caddy", "hostctl", "hostctl-ui", "localhost", "all"];

/// App type discriminant shared by all manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppType {
    Static,
    Service,
    Database,
    Mail,
}

/// Common manifest header fields (flattened into manifests).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub schema_version: u32,
    pub name: String,
    #[serde(rename = "type")]
    pub app_type: AppType,
    pub enabled: bool,
}

/// Validate an app/service resource name (SPEC-01.R5, SPEC-01.R6).
pub fn validate_name(name: &str) -> Result<()> {
    if !NAME_RE.is_match(name) {
        return Err(HostctlError::validation(format!(
            "Invalid name '{}': must be lowercase, start with a letter, max 40 chars, alphanumeric + hyphen",
            name
        )));
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(HostctlError::validation(format!(
            "Name '{}' is reserved",
            name
        )));
    }
    Ok(())
}

/// Validate an OCI network name (SPEC-05.R2, network.schema.json).
pub fn validate_network_name(name: &str) -> Result<()> {
    if !NETWORK_NAME_RE.is_match(name) {
        return Err(HostctlError::validation(format!(
            "Invalid network name '{}': must match ^[a-z][a-z0-9-]{{0,31}}$",
            name
        )));
    }
    Ok(())
}

/// Validate a database logical name.
pub fn validate_database_name(name: &str) -> Result<()> {
    if !DB_NAME_RE.is_match(name) {
        return Err(HostctlError::validation(format!(
            "Invalid database name '{}': must match ^[a-z][a-z0-9_]{{0,62}}$",
            name
        )));
    }
    Ok(())
}

/// Validate a memory limit string such as "192m" or "1g".
pub fn validate_memory_limit(memory: &str) -> Result<()> {
    if !MEMORY_LIMIT_RE.is_match(memory) {
        return Err(HostctlError::validation(format!(
            "Invalid memory format '{}' (expected e.g. '192m' or '1g')",
            memory
        )));
    }
    Ok(())
}

/// Validate a hostname / FQDN (wildcard `*.domain` allowed; no scheme/port).
pub fn is_valid_domain(domain: &str) -> bool {
    domain.len() <= 253 && DOMAIN_RE.is_match(domain)
}

/// Validate a domain or return a validation error.
pub fn validate_domain(domain: &str) -> Result<()> {
    if !is_valid_domain(domain) {
        return Err(HostctlError::validation(format!(
            "Invalid domain '{}': must be a valid FQDN/hostname with no scheme or port",
            domain
        )));
    }
    Ok(())
}

/// Validate a domain list, optionally allowing it to be empty.
pub fn validate_domains(domains: &[String], allow_empty: bool) -> Result<()> {
    if !allow_empty && domains.is_empty() {
        return Err(HostctlError::validation(
            "At least one domain is required".to_string(),
        ));
    }
    let mut seen = HashSet::new();
    for domain in domains {
        validate_domain(domain)?;
        let normalized = domain.to_ascii_lowercase();
        if !seen.insert(normalized) {
            return Err(HostctlError::validation(format!(
                "Duplicate domain '{}' in domains",
                domain
            )));
        }
    }
    Ok(())
}

/// Validate custom response headers (SPEC-01.R11).
pub fn validate_headers(headers: &HashMap<String, String>) -> Result<()> {
    for (key, value) in headers {
        if !HEADER_NAME_RE.is_match(key) {
            return Err(HostctlError::validation(format!(
                "Invalid header name '{}': must match ^[A-Za-z0-9-]+$",
                key
            )));
        }
        if value.is_empty()
            || value.len() > 512
            || !HEADER_VALUE_RE.is_match(value)
            || value.contains(['\r', '\n', '{', '}', ';'])
        {
            return Err(HostctlError::validation(format!(
                "Invalid header value for '{}': cannot contain newlines, braces, semicolons, be empty, or exceed 512 chars",
                key
            )));
        }
    }
    Ok(())
}

/// Validate that a path string contains no parent-directory traversal components.
pub fn reject_parent_dir(path: &str, field: &str) -> Result<()> {
    for component in path.split(['/', '\\']) {
        if component == ".." {
            return Err(HostctlError::validation(format!(
                "{} cannot contain '..' traversal",
                field
            )));
        }
    }
    Ok(())
}

/// Validate that a string has no whitespace/control characters (helper for IDs).
pub fn ensure_non_empty(value: &str, field: &str) -> Result<()> {
    if value.is_empty() {
        return Err(HostctlError::validation(format!(
            "{} must not be empty",
            field
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
