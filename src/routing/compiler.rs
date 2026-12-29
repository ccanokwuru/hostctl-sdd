//! Deterministic structured Caddy route compiler (SPEC-04, ADR-005).
//!
//! Compiles validated `StaticApp` and `WebService` manifests into bounded
//! Caddyfile blocks. No raw manifest-supplied directives are ever emitted;
//! only structured, schema-validated fields are rendered.

use std::collections::{BTreeMap, HashSet};

use crate::core::config::HostConfig;
use crate::core::errors::{HostctlError, Result};
use crate::discovery::scanner::DiscoveredManifests;
use crate::manifest::{MailServerManifest, StaticAppManifest, WebServiceManifest, WwwRedirect};

/// Structured Caddy routing compiler.
pub struct RoutingGenerator;

impl RoutingGenerator {
    /// Compile enabled static apps, enabled public web services, and the
    /// optional public Web UI block into deterministic `routes.caddy` content.
    pub fn compile(
        statics: &[StaticAppManifest],
        services: &[WebServiceManifest],
        mail_servers: &[MailServerManifest],
        host: &HostConfig,
    ) -> Result<String> {
        let mut blocks: Vec<(String, String)> = Vec::new();

        for app in statics.iter().filter(|app| app.base.enabled) {
            blocks.push((app.base.name.clone(), compile_static(app, services)?));
        }

        for svc in services
            .iter()
            .filter(|svc| svc.base.enabled && !svc.domains.is_empty())
        {
            blocks.push((svc.base.name.clone(), compile_service(svc)));
        }

        for mail in mail_servers.iter().filter(|mail| mail.base.enabled) {
            blocks.push((mail.base.name.clone(), compile_mail(mail)));
        }

        blocks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut rendered: Vec<String> = blocks.into_iter().map(|(_, block)| block).collect();
        if let Some(ui_block) = compile_ui_admin(host)? {
            rendered.push(ui_block);
        }

        if rendered.is_empty() {
            return Ok(String::new());
        }
        Ok(format!("{}\n", rendered.join("\n\n")))
    }

    /// Compile directly from a scanned manifest set.
    pub fn compile_discovered(discovered: &DiscoveredManifests) -> Result<String> {
        Self::compile(
            &discovered.statics,
            &discovered.services,
            &discovered.mail_servers,
            &discovered.host_config,
        )
    }
}

fn compile_static(app: &StaticAppManifest, services: &[WebServiceManifest]) -> Result<String> {
    let mut blocks: Vec<String> = Vec::new();

    let (served, redirects) = split_www_domains(app);

    for (source, destination) in redirects {
        blocks.push(format!(
            "{} {{\n    redir https://{}{{uri}} permanent\n}}",
            source, destination
        ));
    }

    let mut lines: Vec<String> = Vec::new();
    let root = static_root_path(&app.base.name, &app.root);
    lines.push(format!("    root * {}", root));
    if app.compression {
        lines.push("    encode zstd gzip".to_string());
    }

    let mut headers: BTreeMap<String, String> = app
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if !headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("X-Frame-Options"))
    {
        headers.insert("X-Frame-Options".to_string(), "SAMEORIGIN".to_string());
    }
    render_headers(&headers, &mut lines);

    let mut subpaths: Vec<_> = app.subpaths.iter().collect();
    subpaths.sort_by(|a, b| {
        b.path
            .len()
            .cmp(&a.path.len())
            .then_with(|| a.path.cmp(&b.path))
    });

    for subpath in subpaths {
        let service = services
            .iter()
            .find(|svc| svc.base.enabled && svc.base.name == subpath.service)
            .ok_or_else(|| {
                HostctlError::validation(format!(
                    "Static app '{}' subpath '{}' references disabled or unknown service '{}'",
                    app.base.name, subpath.path, subpath.service
                ))
            })?;

        let directive = if subpath.strip_prefix {
            "handle_path"
        } else {
            "handle"
        };
        lines.push(format!("    {} {} {{", directive, subpath.path));
        lines.push(format!(
            "        reverse_proxy {}",
            upstream_for_service(service)
        ));
        lines.push("    }".to_string());
    }

    let try_files = format!("try_files {{path}} /{}", app.index);

    if app.subpaths.is_empty() {
        if app.spa {
            lines.push(format!("    {}", try_files));
        }
        lines.push("    file_server".to_string());
    } else {
        // SPEC-04.R2: subpath handles precede the fallback handle so SPA
        // try_files can never swallow reverse-proxied API routes.
        lines.push("    handle {".to_string());
        if app.spa {
            lines.push(format!("        {}", try_files));
        }
        lines.push("        file_server".to_string());
        lines.push("    }".to_string());
    }

    blocks.push(format!("{} {{\n{}\n}}", served.join(", "), lines.join("\n")));
    Ok(blocks.join("\n\n"))
}

fn split_www_domains(app: &StaticAppManifest) -> (Vec<String>, Vec<(String, String)>) {
    let lower_domains: HashSet<String> = app
        .domains
        .iter()
        .map(|d| d.to_ascii_lowercase())
        .collect();
    let original_for = |lower: &str| -> Option<String> {
        app.domains
            .iter()
            .find(|d| d.eq_ignore_ascii_case(lower))
            .cloned()
    };

    let mut served = Vec::new();
    let mut redirects = Vec::new();

    for domain in &app.domains {
        let lower = domain.to_ascii_lowercase();
        match app.www_redirect {
            WwwRedirect::ToApex => {
                if let Some(apex) = lower.strip_prefix("www.") {
                    if lower_domains.contains(apex) {
                        if let Some(apex_original) = original_for(apex) {
                            redirects.push((domain.clone(), apex_original));
                            continue;
                        }
                    }
                }
                served.push(domain.clone());
            }
            WwwRedirect::ToWww => {
                if !lower.starts_with("www.") {
                    let www = format!("www.{}", lower);
                    if lower_domains.contains(&www) {
                        if let Some(www_original) = original_for(&www) {
                            redirects.push((domain.clone(), www_original));
                            continue;
                        }
                    }
                }
                served.push(domain.clone());
            }
            WwwRedirect::None => served.push(domain.clone()),
        }
    }

    redirects.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    (served, redirects)
}

fn compile_service(svc: &WebServiceManifest) -> String {
    let mut lines: Vec<String> = Vec::new();
    if svc.compression {
        lines.push("    encode zstd gzip".to_string());
    }

    let headers: BTreeMap<String, String> = svc
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    render_headers(&headers, &mut lines);

    let upstream = upstream_for_service(svc);
    if let Some(health) = &svc.health {
        lines.push(format!("    reverse_proxy {} {{", upstream));
        lines.push(format!("        health_uri {}", health.path));
        lines.push(format!("        health_interval {}s", health.interval_secs));
        lines.push(format!("        health_timeout {}s", health.timeout_secs));
        lines.push("    }".to_string());
    } else {
        lines.push(format!("    reverse_proxy {}", upstream));
    }

    format!("{} {{\n{}\n}}", svc.domains.join(", "), lines.join("\n"))
}

fn compile_mail(mail: &MailServerManifest) -> String {
    let addresses = mail.route_hostnames().join(", ");
    format!(
        "{} {{\n    reverse_proxy {}:{}\n}}",
        addresses, mail.base.name, mail.proxy_port
    )
}

fn compile_ui_admin(host: &HostConfig) -> Result<Option<String>> {
    if !host.ui.enabled || !host.ui.public_exposure.enabled {
        return Ok(None);
    }

    let domain = host.ui.public_exposure.domain.as_deref().ok_or_else(|| {
        HostctlError::validation(
            "ui.publicExposure.domain is required when public exposure is enabled",
        )
    })?;

    let port = host
        .ui
        .listen
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .ok_or_else(|| {
            HostctlError::validation(format!(
                "Invalid ui.listen address: {}",
                host.ui.listen
            ))
        })?;

    let mut lines: Vec<String> = Vec::new();
    let allowed = &host.ui.public_exposure.allowed_cidrs;
    if !allowed.is_empty() {
        lines.push(format!("    @blocked not remote_ip {}", allowed.join(" ")));
        lines.push("    abort @blocked".to_string());
        lines.push(String::new());
    }
    lines.push(format!(
        "    reverse_proxy host.containers.internal:{} {{",
        port
    ));
    lines.push("        flush_interval -1".to_string());
    lines.push("    }".to_string());

    Ok(Some(format!("{} {{\n{}\n}}", domain, lines.join("\n"))))
}

/// Resolve the upstream `alias:port` on the `public-web` network (SPEC-04.R4).
pub fn upstream_for_service(svc: &WebServiceManifest) -> String {
    let alias = svc
        .networks
        .iter()
        .find(|n| n.name == "public-web")
        .and_then(|n| n.alias.as_deref())
        .unwrap_or(&svc.base.name);
    format!("{}:{}", alias, svc.internal_port)
}

fn static_root_path(app_name: &str, root: &str) -> String {
    let trimmed = root.trim_start_matches("./").trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        format!("/srv/sites/{}/current", app_name)
    } else {
        format!("/srv/sites/{}/current/{}", app_name, trimmed)
    }
}

fn render_headers(headers: &BTreeMap<String, String>, lines: &mut Vec<String>) {
    if headers.is_empty() {
        return;
    }
    lines.push("    header {".to_string());
    for (name, value) in headers {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        lines.push(format!("        {} \"{}\"", name, escaped));
    }
    lines.push("    }".to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{AppConfig, AppType, HealthConfig, NetworkAttachment, SubpathConfig};
    use std::collections::HashMap;

    fn app_config(name: &str, app_type: AppType) -> AppConfig {
        AppConfig {
            schema_version: 1,
            name: name.to_string(),
            app_type,
            enabled: true,
        }
    }

    fn static_app(name: &str, domains: &[&str]) -> StaticAppManifest {
        StaticAppManifest {
            base: app_config(name, AppType::Static),
            domains: domains.iter().map(|d| d.to_string()).collect(),
            www_redirect: WwwRedirect::None,
            root: ".".to_string(),
            index: "index.html".to_string(),
            spa: false,
            compression: true,
            headers: HashMap::new(),
            subpaths: Vec::new(),
        }
    }

    fn service(name: &str, domains: &[&str]) -> WebServiceManifest {
        WebServiceManifest {
            base: app_config(name, AppType::Service),
            domains: domains.iter().map(|d| d.to_string()).collect(),
            image: "docker.io/library/api:1".to_string(),
            internal_port: 3000,
            protocol: "http".to_string(),
            websocket: false,
            compression: true,
            headers: HashMap::new(),
            networks: vec![NetworkAttachment {
                name: "public-web".to_string(),
                alias: Some(name.to_string()),
            }],
            database: None,
            health: None,
            resources: None,
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        }
    }

    #[test]
    fn subpath_ordering_is_longest_prefix_first_and_strip_uses_handle_path() {
        let mut app = static_app("app", &["app.example.com"]);
        app.spa = true;
        app.subpaths = vec![
            SubpathConfig {
                path: "/api/*".to_string(),
                service: "api".to_string(),
                strip_prefix: false,
                websocket: true,
            },
            SubpathConfig {
                path: "/api/v2/*".to_string(),
                service: "api".to_string(),
                strip_prefix: true,
                websocket: false,
            },
        ];
        let svc = service("api", &[]);
        let out = RoutingGenerator::compile(&[app], &[svc], &[], &HostConfig::default()).unwrap();
        let v2 = out.find("handle_path /api/v2/*").unwrap();
        let v1 = out.find("handle /api/*").unwrap();
        let fallback = out.find("    handle {").unwrap();
        assert!(v2 < v1 && v1 < fallback);
        assert!(out.contains("try_files {path} /index.html"));
        assert!(out.contains("reverse_proxy api:3000"));
    }

    #[test]
    fn disabled_and_private_resources_are_omitted() {
        let mut disabled = static_app("off", &["off.example.com"]);
        disabled.base.enabled = false;
        let private = service("worker", &[]);
        let out = RoutingGenerator::compile(
            &[disabled],
            &[private],
            &[],
            &HostConfig::default(),
        )
        .unwrap();
        assert_eq!(out, "");
    }

    #[test]
    fn health_directives_and_custom_headers_are_emitted() {
        let mut svc = service("api", &["api.example.com"]);
        svc.health = Some(HealthConfig {
            path: "/health".to_string(),
            interval_secs: 30,
            timeout_secs: 5,
            startup_timeout_secs: 90,
        });
        svc.headers
            .insert("X-Content-Type-Options".to_string(), "nosniff".to_string());
        let out = RoutingGenerator::compile(&[], &[svc], &[], &HostConfig::default()).unwrap();
        assert!(out.contains("health_uri /health"));
        assert!(out.contains("health_interval 30s"));
        assert!(out.contains("health_timeout 5s"));
        assert!(out.contains("X-Content-Type-Options \"nosniff\""));
    }

    #[test]
    fn ui_admin_block_respects_cidrs() {
        let mut host = HostConfig::default();
        host.ui.public_exposure.enabled = true;
        host.ui.public_exposure.domain = Some("panel.example.com".to_string());
        host.ui.public_exposure.allowed_cidrs = vec!["10.0.0.0/8".to_string()];
        let out = RoutingGenerator::compile(&[], &[], &[], &host).unwrap();
        assert!(out.contains("@blocked not remote_ip 10.0.0.0/8"));
        assert!(out.contains("abort @blocked"));
        assert!(out.contains("reverse_proxy host.containers.internal:9090"));
        assert!(out.contains("flush_interval -1"));

        host.ui.public_exposure.allowed_cidrs.clear();
        let out = RoutingGenerator::compile(&[], &[], &[], &host).unwrap();
        assert!(!out.contains("@blocked"));
        assert!(out.contains("flush_interval -1"));
    }
}
