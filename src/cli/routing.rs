//! Caddy routing management commands: show, validate, reload (SPEC-07, SPEC-04).

use std::future::Future;

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::{HostctlError, Result};
use crate::routing::{
    active_routes_path, apply_routes, compile_routes_from_root, validate_routes, RealCaddyCli,
};

/// Routing management commands
#[derive(Debug, Subcommand)]
pub enum RoutesCmd {
    /// Show compiled routes
    Show(ShowArgs),

    /// Validate routes configuration
    Validate(ValidateArgs),

    /// Reload Caddy with new routes
    Reload(ReloadArgs),
}

/// Show arguments
#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Validate arguments
#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Reload arguments
#[derive(Debug, Args)]
pub struct ReloadArgs {
    /// Force reload even if validation fails (validation is never bypassed)
    #[arg(long)]
    pub force: bool,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

impl RoutesCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            RoutesCmd::Show(args) => show_cmd(args, global),
            RoutesCmd::Validate(args) => validate_cmd(args, global),
            RoutesCmd::Reload(args) => reload_cmd(args, global),
        }
    }
}

fn block_on<F: Future>(future: F) -> Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HostctlError::io_error(format!("Failed to start async runtime: {}", e)))?;
    Ok(runtime.block_on(future))
}

fn unsupported_yaml(format: OutputFormat) -> Result<()> {
    if matches!(format, OutputFormat::Yaml) {
        return Err(HostctlError::Unsupported(
            "YAML output is not supported; use --json".to_string(),
        ));
    }
    Ok(())
}

fn show_cmd(args: ShowArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    unsupported_yaml(args.format)?;
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let compiled = compile_routes_from_root(&ctx.root)?;
    let active_path = active_routes_path(&ctx.root);
    let active = std::fs::read_to_string(&active_path).ok();
    let matches_active = active.as_deref() == Some(compiled.as_str());

    if global.json || matches!(args.format, OutputFormat::Json) {
        let output = serde_json::json!({
            "compiled": compiled,
            "activePath": active_path,
            "active": active,
            "matchesActive": matches_active,
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        print!("{}", compiled);
        if compiled.is_empty() {
            println!("# No enabled routes");
        }
    }

    Ok(())
}

fn validate_cmd(args: ValidateArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    unsupported_yaml(args.format)?;
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let compiled = compile_routes_from_root(&ctx.root)?;
    let caddy = RealCaddyCli::new(&ctx.runtime());
    block_on(validate_routes(&ctx.root, &compiled, &caddy))??;

    if global.json || matches!(args.format, OutputFormat::Json) {
        let output = serde_json::json!({
            "valid": true,
            "stagingPath": crate::routing::staging_routes_path(&ctx.root),
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("Routes validation succeeded");
    }

    Ok(())
}

fn reload_cmd(args: ReloadArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    // `--force` is retained for CLI compatibility only; CONST-08 forbids
    // skipping validation before swapping routes.
    let _ = args.force;

    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let compiled = compile_routes_from_root(&ctx.root)?;
    let caddy = RealCaddyCli::new(&ctx.runtime());

    if global.dry_run {
        block_on(validate_routes(&ctx.root, &compiled, &caddy))??;
        if global.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "dryRun": true,
                    "valid": true,
                    "reloaded": false,
                }))?
            );
        } else {
            println!("DRY RUN: routes validated; live routes not swapped or reloaded");
        }
        return Ok(());
    }

    block_on(apply_routes(&ctx.root, &compiled, &caddy))??;

    if global.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "reloaded": true,
                "path": active_routes_path(&ctx.root),
            }))?
        );
    } else {
        println!(
            "Routes compiled, validated, and reloaded ({})",
            active_routes_path(&ctx.root).display()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_routes_cmd_variants() {
        let _ = RoutesCmd::Show(ShowArgs {
            format: OutputFormat::Table,
        });
        let _ = RoutesCmd::Validate(ValidateArgs {
            format: OutputFormat::Table,
        });
        let _ = RoutesCmd::Reload(ReloadArgs { force: false });
    }
}
