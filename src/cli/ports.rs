//! Port allocation management commands

use clap::{Args, Parser, Subcommand};
use crate::core::errors::{HostctlError, Result};

/// Port management commands
#[derive(Debug, Subcommand)]
pub enum PortsCmd {
    /// Show port allocations
    Show(ShowArgs),

    /// Allocate a port
    Allocate(AllocateArgs),

    /// Release a port
    Release(ReleaseArgs),
}

/// Show arguments
#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Allocate arguments
#[derive(Debug, Args)]
pub struct AllocateArgs {
    /// Service name
    #[arg(value_name = "SERVICE")]
    pub service: String,

    /// Preferred port (optional)
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
}

/// Release arguments
#[derive(Debug, Args)]
pub struct ReleaseArgs {
    /// Service name
    #[arg(value_name = "SERVICE")]
    pub service: String,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

impl PortsCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            PortsCmd::Show(args) => show_cmd(args, global),
            PortsCmd::Allocate(args) => allocate_cmd(args, global),
            PortsCmd::Release(args) => release_cmd(args, global),
        }
    }
}

fn show_cmd(args: ShowArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Port allocations from {}...", ctx.ports_path().display());
    }

    Err(HostctlError::Unsupported(
        "Ports show not yet implemented (Phase 2)".to_string(),
    ))
}

fn allocate_cmd(args: AllocateArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Allocating port for service '{}'...", args.service);
    }

    Err(HostctlError::Unsupported(
        "Ports allocate not yet implemented (Phase 2)".to_string(),
    ))
}

fn release_cmd(args: ReleaseArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Releasing port for service '{}'...", args.service);
    }

    Err(HostctlError::Unsupported(
        "Ports release not yet implemented (Phase 2)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ports_cmd_variants() {
        let _ = PortsCmd::Show(ShowArgs { format: OutputFormat::Table });
    }
}