//! Static app manifest (`@statics/<name>/app.json`, `static-app.schema.json`).

use std::collections::HashMap;

use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::errors::{HostctlError, Result};
use crate::manifest::{
    reject_parent_dir, validate_domains, validate_headers, validate_name, AppConfig, AppType,
    MANIFEST_SCHEMA_VERSION,
};

lazy_static! {
    static ref STATIC_ROOT_RE: Regex =
        Regex::new(r"^(\.[a-zA-Z0-9._-]*|[a-zA-Z0-9._-]+(/[a-zA-Z0-9._-]+)*)$").unwrap();
    static ref INDEX_RE: Regex = Regex::new(r"^[a-zA-Z0-9._-]+$").unwrap();
    static ref SUBPATH_PATH_RE: Regex = Regex::new(r"^/[a-zA-Z0-9/_*.-]+$").unwrap();
}

fn default_www_redirect() -> WwwRedirect {
    WwwRedirect::None
}

fn default_root() -> String {
    ".".to_string()
}

fn default_index() -> String {
    "index.html".to_string()
}

fn default_true() -> bool {
    true
}

/// WWW redirect mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WwwRedirect {
    None,
    ToApex,
    ToWww,
}

impl Default for WwwRedirect {
    fn default() -> Self {
        WwwRedirect::None
    }
}

/// Subpath routing from a static site to a web service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubpathConfig {
    pub path: String,
    pub service: String,
    #[serde(default)]
    pub strip_prefix: bool,
    #[serde(default)]
    pub websocket: bool,
}

/// Static app manifest (app.json in @statics/<name>/).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticAppManifest {
    #[serde(flatten)]
    pub base: AppConfig,

    /// Domains to serve (at least 1).
    pub domains: Vec<String>,

    /// WWW redirect behavior.
    #[serde(default = "default_www_redirect")]
    pub www_redirect: WwwRedirect,

    /// Root directory within the deployed release.
    #[serde(default = "default_root")]
    pub root: String,

    /// Index file.
    #[serde(default = "default_index")]
    pub index: String,

    /// SPA fallback mode.
    #[serde(default)]
    pub spa: bool,

    /// Enable compression.
    #[serde(default = "default_true")]
    pub compression: bool,

    /// Custom headers.
    #[serde(default)]
    pub headers: HashMap<String, String>,

    /// Subpath routing to web services.
    #[serde(default)]
    pub subpaths: Vec<SubpathConfig>,
}

impl StaticAppManifest {
    /// Validate fields without cross-manifest service references.
    pub fn validate_syntax(&self) -> Result<()> {
        if self.base.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(HostctlError::validation(format!(
                "Unsupported schemaVersion: {} (expected {})",
                self.base.schema_version, MANIFEST_SCHEMA_VERSION
            )));
        }

        validate_name(&self.base.name)?;

        if !matches!(self.base.app_type, AppType::Static) {
            return Err(HostctlError::validation(
                "Static app manifest must have type 'static'".to_string(),
            ));
        }

        validate_domains(&self.domains, false)?;

        // SPEC-01.R10: relative path inside release, no leading '/' or '..'
        if self.root.starts_with('/')
            || self.root.is_empty()
            || !STATIC_ROOT_RE.is_match(&self.root)
            || self.root == ".."
        {
            return Err(HostctlError::validation(format!(
                "Invalid root '{}': must be a relative path without '..'",
                self.root
            )));
        }
        reject_parent_dir(&self.root, "root")?;

        if !INDEX_RE.is_match(&self.index) {
            return Err(HostctlError::validation(format!(
                "Invalid index filename '{}'",
                self.index
            )));
        }

        validate_headers(&self.headers)?;

        for subpath in &self.subpaths {
            if !SUBPATH_PATH_RE.is_match(&subpath.path) {
                return Err(HostctlError::validation(format!(
                    "Invalid subpath path '{}': must match ^/[a-zA-Z0-9/_*.-]+$",
                    subpath.path
                )));
            }
            validate_name(&subpath.service)?;
        }

        Ok(())
    }

    /// Validate the static app manifest, checking subpath service references.
    pub fn validate(&self, existing_services: &[String]) -> Result<()> {
        self.validate_syntax()?;

        for subpath in &self.subpaths {
            if !existing_services.contains(&subpath.service) {
                return Err(HostctlError::validation(format!(
                    "Subpath '{}' references unknown service '{}'",
                    subpath.path, subpath.service
                )));
            }
        }

        Ok(())
    }

    /// Domains effectively claimed by this static app, including the expanded
    /// `www.` alias when `wwwRedirect` is `to-apex` or `to-www` (SPEC-02.R5).
    pub fn effective_domains(&self) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for domain in &self.domains {
            let mut candidates = vec![domain.clone()];
            if let Some(alias) = www_alias_for(domain, &self.www_redirect) {
                candidates.push(alias);
            }
            for candidate in candidates {
                let key = candidate.to_ascii_lowercase();
                if seen.insert(key) {
                    result.push(candidate);
                }
            }
        }
        result
    }
}

/// Compute the paired `www.`/apex alias when a redirect mode is active.
fn www_alias_for(domain: &str, redirect: &WwwRedirect) -> Option<String> {
    if matches!(redirect, WwwRedirect::None) || domain.starts_with("*.") {
        return None;
    }
    if let Some(apex) = domain.strip_prefix("www.") {
        Some(apex.to_string())
    } else {
        Some(format!("www.{}", domain))
    }
}
