//! Caddy routing management commands

use clap::{Args, Parser, Subcommand};
use crate::core::errors::{HostctlError, Result};

/// Routing management commands
#[derive(Debug, Subcommand)]
pub enum RoutesCmd {
    /// Show current routes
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
    /// Force reload even if validation fails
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

fn show_cmd(args: ShowArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Showing routes from {}...", ctx.routes_caddy_path().display());
    }

    Err(HostctlError::Unsupported(
        "Routes show not yet implemented (Phase 3)".to_string(),
    ))
}

fn validate_cmd(args: ValidateArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Validating routes...");
    }

    Err(HostctlError::Unsupported(
        "Routes validate not yet implemented (Phase 3)".to_string(),
    ))
}

fn reload_cmd(args: ReloadArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Reloading Caddy...");
    }

    Err(HostctlError::Unsupported(
        "Routes reload not yet implemented (Phase 3)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_routes_cmd_variants() {
        let _ = RoutesCmd::Show(ShowArgs { format: OutputFormat::Table });
        let _ = RoutesCmd::Validate(ValidateArgs { format: OutputFormat::Table });
    }
}