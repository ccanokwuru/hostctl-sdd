//! Mail server management commands (`hostctl mail *`, SPEC-12).

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::{HostctlError, Result};
use crate::mail::{
    list_mail_manifests, load_mail_manifest, MailDirs, MailInstallOptions, RealMailRuntime,
};
use crate::manifest::{
    AppConfig, AppType, MailEngine, MailServerManifest, MailTlsMode, MANIFEST_SCHEMA_VERSION,
};

/// Mail server management commands.
#[derive(Debug, Subcommand)]
pub enum MailCmd {
    /// Install or update a UwUMail server workload and start its systemd unit
    Install(InstallArgs),

    /// List discovered mail server manifests
    List,
}

/// Arguments for `hostctl mail install`.
#[derive(Debug, Args)]
pub struct InstallArgs {
    /// Mail server workload name (directory under @infrastructure/mail)
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Public server hostname (required on first install, e.g. mail.example.com)
    #[arg(long, value_name = "FQDN")]
    pub hostname: Option<String>,

    /// Hosted mail domain (repeatable, at least one on first install)
    #[arg(long = "domain", value_name = "DOMAIN")]
    pub domains: Vec<String>,

    /// Container image override
    #[arg(long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// TLS mode for mail listeners
    #[arg(long, value_enum, value_name = "MODE")]
    pub tls_mode: Option<TlsModeArg>,

    /// Disable ManageSieve (port 4190)
    #[arg(long)]
    pub no_managesieve: bool,

    /// Trusted reverse proxy IP/CIDR (repeatable; never hostnames)
    #[arg(long = "trusted-proxy", value_name = "IP_OR_CIDR")]
    pub trusted_proxies: Vec<String>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum TlsModeArg {
    Acme,
    SelfSigned,
}

impl TlsModeArg {
    fn to_mode(self) -> MailTlsMode {
        match self {
            TlsModeArg::Acme => MailTlsMode::Acme,
            TlsModeArg::SelfSigned => MailTlsMode::SelfSigned,
        }
    }
}

impl MailCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            MailCmd::Install(args) => install_cmd(args, global),
            MailCmd::List => list_cmd(global),
        }
    }
}

fn context_for(global: &crate::cli::GlobalFlags) -> Result<HostContext> {
    if global.dry_run {
        HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)
    } else {
        HostContext::new(global.root.as_deref(), global.lock_timeout)
    }
}

fn build_manifest(
    root: &std::path::Path,
    args: &InstallArgs,
) -> Result<MailServerManifest> {
    let existing = match load_mail_manifest(root, &args.name) {
        Ok(manifest) => Some(manifest),
        Err(HostctlError::NotFound(_)) => None,
        Err(e) => return Err(e),
    };

    let hostname = args
        .hostname
        .clone()
        .or_else(|| existing.as_ref().map(|m| m.hostname.clone()))
        .ok_or_else(|| {
            HostctlError::validation("--hostname is required on first mail install".to_string())
        })?;
    let domains = if !args.domains.is_empty() {
        args.domains.clone()
    } else if let Some(manifest) = &existing {
        manifest.domains.clone()
    } else {
        return Err(HostctlError::validation(
            "at least one --domain is required on first mail install".to_string(),
        ));
    };

    let mut manifest = existing.unwrap_or_else(|| MailServerManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: args.name.clone(),
            app_type: AppType::Mail,
            enabled: true,
        },
        engine: MailEngine::UwuMail,
        hostname: hostname.clone(),
        domains: domains.clone(),
        image: "ghcr.io/minifyx/uwumail-server:latest".to_string(),
        proxy_port: 8080,
        networks: vec!["public-web".to_string()],
        resources: None,
        managesieve: true,
        tls_mode: MailTlsMode::Acme,
        trusted_proxies: Vec::new(),
        env_file: "deployment.env".to_string(),
    });

    manifest.base.enabled = true;
    manifest.hostname = hostname;
    manifest.domains = domains;
    if let Some(image) = &args.image {
        manifest.image = image.clone();
    }
    if let Some(mode) = args.tls_mode {
        manifest.tls_mode = mode.to_mode();
    }
    if args.no_managesieve {
        manifest.managesieve = false;
    }
    if !args.trusted_proxies.is_empty() {
        manifest.trusted_proxies = args.trusted_proxies.clone();
    }
    manifest.validate_syntax()?;
    Ok(manifest)
}

fn install_cmd(args: InstallArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = context_for(&global)?;
    let manifest = build_manifest(&ctx.root, &args)?;
    // Fail early with the cross-manifest rules (e.g. duplicate mail server).
    let discovered = crate::discovery::DiscoveryManager::scan(&ctx.root)?;
    let owner = discovered
        .mail_servers
        .iter()
        .find(|m| m.base.name == manifest.base.name);
    if owner.is_none() {
        if let Some(other) = discovered
            .mail_servers
            .iter()
            .find(|m| m.base.enabled && m.base.name != manifest.base.name)
        {
            return Err(HostctlError::validation(format!(
                "Mail server '{}' conflicts with enabled mail server '{}' (fixed ports 25/465/587/993; SPEC-02.R10)",
                manifest.base.name, other.base.name
            )));
        }
    }

    let runtime = RealMailRuntime::new(ctx.runtime());
    let dirs = MailDirs::default();
    let result = crate::mail::install::install_mail_server_with_dirs(
        &ctx.root,
        &ctx.config,
        &manifest,
        &runtime,
        &MailInstallOptions {
            dry_run: global.dry_run,
        },
        &dirs,
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would install mail server '{}' (UwUMail) for {} hosting {} and start {}",
            result.name,
            result.hostname,
            result.domains.join(", "),
            result.unit
        );
    } else {
        println!(
            "Installed mail server '{}' (UwUMail) for {} hosting {} and started {}",
            result.name,
            result.hostname,
            result.domains.join(", "),
            result.unit
        );
        println!("Config written to {}", result.config_path);
        println!("Next: run `hostctl sync` to publish Caddy routes, then open https://{}/setup using the one-time code from `{} logs -f hostctl-mail-{}`.", result.hostname, ctx.config.runtime.resolve().binary(), result.name);
        println!("Important: configure PTR/rDNS, MX/SPF/DKIM/DMARC/MTA-STS DNS records, and provider firewall TCP 25/465/587/993 (+4190).");
    }
    Ok(())
}

fn list_cmd(global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let manifests = list_mail_manifests(&ctx.root)?;
    if global.json {
        println!("{}", serde_json::to_string_pretty(&manifests)?);
    } else if manifests.is_empty() {
        println!("No mail servers found under @infrastructure/mail/.");
    } else {
        println!("{:<20} {:<10} {:<28} {:<12} DOMAINS", "NAME", "ENABLED", "HOSTNAME", "ENGINE");
        for mail in &manifests {
            println!(
                "{:<20} {:<10} {:<28} {:<12} {}",
                mail.base.name,
                if mail.base.enabled { "yes" } else { "no" },
                mail.hostname,
                mail.engine.as_str(),
                mail.domains.join(", ")
            );
        }
    }
    Ok(())
}
