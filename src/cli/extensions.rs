//! Extension management commands (`hostctl ext *`, SPEC-13).

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::Result;
use crate::extensions::{apply_extension, list_extensions};

/// Declarative extension commands.
#[derive(Debug, Subcommand)]
pub enum ExtCmd {
    /// List discovered extension templates
    List,

    /// Materialize a web service manifest from an extension template
    Apply(ApplyArgs),
}

/// Arguments for `hostctl ext apply`.
#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// Extension name under @extensions/<name>/extension.json
    #[arg(value_name = "EXTENSION")]
    pub extension: String,

    /// New web service name (directory under @web-services)
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Public domain for the service (repeatable; omit for a private service)
    #[arg(long = "domain", value_name = "DOMAIN")]
    pub domains: Vec<String>,

    /// Override the extension template image
    #[arg(long, value_name = "IMAGE")]
    pub image: Option<String>,
}

impl ExtCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            ExtCmd::List => list_cmd(global),
            ExtCmd::Apply(args) => apply_cmd(args, global),
        }
    }
}

fn list_cmd(global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let extensions = list_extensions(&ctx.root)?;
    if global.json {
        println!("{}", serde_json::to_string_pretty(&extensions)?);
    } else if extensions.is_empty() {
        println!("No extensions found under @extensions/.");
    } else {
        println!(
            "{:<24} {:<12} {:<10} {:<16} DESCRIPTION",
            "NAME", "VERSION", "ENABLED", "KIND"
        );
        for ext in &extensions {
            println!(
                "{:<24} {:<12} {:<10} {:<16} {}",
                ext.name,
                ext.version,
                if ext.enabled { "yes" } else { "no" },
                ext.kind.as_str(),
                ext.description
            );
        }
    }
    Ok(())
}

fn apply_cmd(args: ApplyArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = if global.dry_run {
        HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?
    } else {
        HostContext::new(global.root.as_deref(), global.lock_timeout)?
    };
    let result = apply_extension(
        &ctx.root,
        &args.extension,
        &args.name,
        args.domains,
        args.image.as_deref(),
        global.dry_run,
    )?;
    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would create web service '{}' from extension '{}' ({}) with image {} and internal port {}",
            result.name, result.extension, result.version, result.image, result.internal_port
        );
    } else {
        println!(
            "Created web service '{}' from extension '{}' ({}) at {}",
            result.name, result.extension, result.version, result.manifest_path
        );
        println!("Next: run `hostctl sync` to reconcile the registry, units, and routes.");
    }
    Ok(())
}
