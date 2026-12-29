//! CLI module for hostctl
//!
//! Implements the command structure per SPEC-07.

pub mod apps;
pub mod databases;
pub mod extensions;
pub mod infra;
pub mod mail;
pub mod networks;
pub mod ports;
pub mod routing;
pub mod system;
pub mod ui;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::core::errors::Result;

/// Global flags for all commands (SPEC-07)
#[derive(Debug, Clone, clap::Args)]
pub struct GlobalFlags {
    /// Override HOSTCTL_ROOT directory
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<PathBuf>,

    /// Output as JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Dry-run mode (show what would be done)
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Assume yes for confirmations
    #[arg(long, global = true)]
    pub yes: bool,

    /// Lock timeout in seconds
    #[arg(long, global = true, value_name = "SECS", default_value = "5")]
    pub lock_timeout: u64,

    /// Verbosity level (-v, -vv, -vvv)
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

/// Top-level CLI definition
#[derive(Debug, Parser)]
#[command(
    name = "hostctl",
    version,
    about = "Lightweight VPS management tool (CLI + socket-activated Web UI)",
    long_about = "hostctl manages containerized workloads on resource-constrained VPS using a rootless OCI runtime (Podman or Docker), native systemd user units, Caddy, and systemd."
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalFlags,

    #[command(subcommand)]
    pub command: Commands,
}

/// All available commands
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// System management commands
    #[command(subcommand)]
    System(system::SystemCmd),

    /// Static app and web service commands
    #[command(subcommand)]
    Apps(apps::AppsCmd),

    /// Network management
    #[command(subcommand)]
    Networks(networks::NetworksCmd),

    /// Database management (`hostctl db ...`)
    #[command(name = "db", subcommand)]
    Db(databases::DbCmd),

    /// Lightweight mail server management (`hostctl mail ...`)
    #[command(name = "mail", subcommand)]
    Mail(mail::MailCmd),

    /// Declarative extension templates (`hostctl ext ...`)
    #[command(name = "ext", subcommand)]
    Ext(extensions::ExtCmd),

    /// Caddy routing management
    #[command(subcommand)]
    Routes(routing::RoutesCmd),

    /// Port allocation
    #[command(subcommand)]
    Ports(ports::PortsCmd),

    /// Infrastructure services (Caddy, databases)
    #[command(subcommand)]
    Infra(infra::InfraCmd),

    /// Web UI management
    #[command(subcommand)]
    Ui(ui::UiCmd),
}

impl Cli {
    /// Run the CLI command
    pub fn run(self) -> Result<()> {
        // Set up logging based on verbosity
        if self.global.verbose > 0 {
            std::env::set_var(
                "RUST_LOG",
                match self.global.verbose {
                    1 => "info",
                    2 => "debug",
                    _ => "trace",
                },
            );
        }

        match self.command {
            Commands::System(cmd) => cmd.run(self.global),
            Commands::Apps(cmd) => cmd.run(self.global),
            Commands::Networks(cmd) => cmd.run(self.global),
            Commands::Db(cmd) => cmd.run(self.global),
            Commands::Mail(cmd) => cmd.run(self.global),
            Commands::Ext(cmd) => cmd.run(self.global),
            Commands::Routes(cmd) => cmd.run(self.global),
            Commands::Ports(cmd) => cmd.run(self.global),
            Commands::Infra(cmd) => cmd.run(self.global),
            Commands::Ui(cmd) => cmd.run(self.global),
        }
    }
}