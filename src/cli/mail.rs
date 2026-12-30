//! Mail server management commands (`hostctl mail *`, SPEC-12).

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::Result;
use crate::mail::{
    build_mail_manifest, list_mail_manifests, validate_mail_conflicts, MailDirs, MailInstallOptions,
    MailManifestSpec, RealMailRuntime,
};
use crate::manifest::MailTlsMode;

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

fn install_cmd(args: InstallArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = context_for(&global)?;
    let spec = MailManifestSpec {
        name: args.name.clone(),
        hostname: args.hostname.clone(),
        domains: args.domains.clone(),
        image: args.image.clone(),
        tls_mode: args.tls_mode.map(|m| m.to_mode()),
        managesieve: if args.no_managesieve {
            Some(false)
        } else {
            None
        },
        trusted_proxies: args.trusted_proxies.clone(),
    };
    let manifest = build_mail_manifest(&ctx.root, &spec)?;
    validate_mail_conflicts(&ctx.root, &manifest)?;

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
