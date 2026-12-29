//! Deterministic UwUMail `config.toml` renderer (SPEC-12.R7..R9).

use crate::core::config::HostConfig;
use crate::manifest::MailServerManifest;

pub const ACME_STAGING_DIRECTORY: &str =
    "https://acme-staging-v02.api.letsencrypt.org/directory";

/// Escape a TOML basic string value.
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render the minimal `config.toml` for a UwUMail server.
pub fn render_mail_config(mail: &MailServerManifest, host: &HostConfig) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("hostname = {}", toml_string(&mail.hostname.to_ascii_lowercase())));
    lines.push("data_dir = \"/data\"".to_string());
    lines.push(String::new());
    lines.push("[listen]".to_string());
    lines.push("smtp = \"[::]:25\"".to_string());
    lines.push("submission = \"[::]:587\"".to_string());
    lines.push("submissions = \"[::]:465\"".to_string());
    lines.push("imaps = \"[::]:993\"".to_string());
    if mail.managesieve {
        lines.push("managesieve = \"[::]:4190\"".to_string());
    } else {
        lines.push("managesieve = \"\"".to_string());
    }
    lines.push("http = \"\"".to_string());
    lines.push("https = \"\"".to_string());
    lines.push(format!("proxy = \"[::]:{}\"", mail.proxy_port));
    lines.push(String::new());
    lines.push("[tls]".to_string());
    lines.push(format!("mode = {}", toml_string(mail.tls_mode.as_str())));
    lines.push(format!("acme_email = {}", toml_string(&host.acme_email)));
    if host.acme_staging {
        lines.push(format!("acme_directory = {}", toml_string(ACME_STAGING_DIRECTORY)));
    }
    lines.push(String::new());
    lines.push("[http]".to_string());
    let proxies: Vec<String> = mail.trusted_proxies.iter().map(|p| toml_string(p)).collect();
    lines.push(format!("trusted_proxies = [{}]", proxies.join(", ")));
    lines.push(String::new());
    lines.join("\n")
}
