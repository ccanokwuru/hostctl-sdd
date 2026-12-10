//! Infrastructure management commands (Caddy, databases)

use clap::{Args, Parser, Subcommand};
use crate::core::errors::{HostctlError, Result};

/// Infrastructure management commands
#[derive(Debug, Subcommand)]
pub enum InfraCmd {
    /// Start infrastructure services
    Start(StartArgs),

    /// Stop infrastructure services
    Stop(StopArgs),

    /// Show infrastructure status
    Status(StatusArgs),

    /// Cleanup unused resources
    Cleanup(CleanupArgs),
}

/// Start arguments
#[derive(Debug, Args)]
pub struct StartArgs {
    /// Service to start (caddy, postgres, mariadb, or all)
    #[arg(value_name = "SERVICE")]
    pub service: Option<String>,
}

/// Stop arguments
#[derive(Debug, Args)]
pub struct StopArgs {
    /// Service to stop (caddy, postgres, mariadb, or all)
    #[arg(value_name = "SERVICE")]
    pub service: Option<String>,
}

/// Status arguments
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Cleanup arguments
#[derive(Debug, Args)]
pub struct CleanupArgs {
    /// Dry run
    #[arg(long)]
    pub dry_run: bool,

    /// Remove stopped containers
    #[arg(long)]
    pub containers: bool,

    /// Remove unused volumes
    #[arg(long)]
    pub volumes: bool,

    /// Remove unused networks
    #[arg(long)]
    pub networks: bool,

    /// Remove old releases (beyond retention)
    #[arg(long)]
    pub releases: bool,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

impl InfraCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            InfraCmd::Start(args) => start_cmd(args, global),
            InfraCmd::Stop(args) => stop_cmd(args, global),
            InfraCmd::Status(args) => status_cmd(args, global),
            InfraCmd::Cleanup(args) => cleanup_cmd(args, global),
        }
    }
}

fn start_cmd(args: StartArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    let service = args.service.as_deref().unwrap_or("all");
    if !global.json {
        println!("Starting infrastructure service '{}'...", service);
    }

    Err(HostctlError::Unsupported(
        "Infra start not yet implemented (Phase 2+)".to_string(),
    ))
}

fn stop_cmd(args: StopArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    let service = args.service.as_deref().unwrap_or("all");
    if !global.json {
        println!("Stopping infrastructure service '{}'...", service);
    }

    Err(HostctlError::Unsupported(
        "Infra stop not yet implemented (Phase 2+)".to_string(),
    ))
}

fn status_cmd(args: StatusArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Infrastructure status...");
    }

    Err(HostctlError::Unsupported(
        "Infra status not yet implemented (Phase 2+)".to_string(),
    ))
}

fn cleanup_cmd(args: CleanupArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        if args.dry_run {
            println!("DRY RUN: Would cleanup...");
        } else {
            println!("Cleaning up...");
        }
    }

    Err(HostctlError::Unsupported(
        "Infra cleanup not yet implemented (Phase 6)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_infra_cmd_variants() {
        let _ = InfraCmd::Start(StartArgs { service: None });
        let _ = InfraCmd::Status(StatusArgs { format: OutputFormat::Table });
    }
}