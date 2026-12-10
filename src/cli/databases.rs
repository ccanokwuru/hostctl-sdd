//! Database management commands

use clap::{Args, Parser, Subcommand};
use crate::core::errors::{HostctlError, Result};

/// Database management commands
#[derive(Debug, Subcommand)]
pub enum DatabasesCmd {
    /// Install a database engine (postgres or mariadb)
    Install(InstallArgs),

    /// Create a database for an app
    Create(CreateArgs),

    /// List databases
    List(ListArgs),

    /// Show database connection info
    Connection(ConnectionArgs),

    /// Backup a database
    Backup(BackupArgs),

    /// Restore a database from backup
    Restore(RestoreArgs),

    /// Drop a database
    Drop(DropArgs),
}

/// Install database engine arguments
#[derive(Debug, Args)]
pub struct InstallArgs {
    /// Engine type
    #[arg(value_enum)]
    pub engine: DatabaseEngine,

    /// Version (e.g., "17" for postgres, "11.4" for mariadb)
    #[arg(long)]
    pub version: Option<String>,

    /// Memory limit
    #[arg(long, default_value = "256m")]
    pub memory: String,

    /// CPU limit
    #[arg(long, default_value = "0.4")]
    pub cpus: f32,
}

/// Create database arguments
#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Database name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Engine (postgres or mariadb)
    #[arg(long, value_enum)]
    pub engine: DatabaseEngine,

    /// Owning app/service name
    #[arg(long, value_name = "APP")]
    pub app: Option<String>,
}

/// List arguments
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by engine
    #[arg(long, value_enum)]
    pub engine: Option<DatabaseEngine>,

    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Connection arguments
#[derive(Debug, Args)]
pub struct ConnectionArgs {
    /// Database name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Backup arguments
#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Database name
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// Restore arguments
#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// Database name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Backup file path
    #[arg(long, value_name = "FILE")]
    pub file: String,

    /// Confirm restore
    #[arg(long, value_name = "NAME")]
    pub confirm: Option<String>,
}

/// Drop arguments
#[derive(Debug, Args)]
pub struct DropArgs {
    /// Database name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Confirm drop (required with --yes)
    #[arg(long, value_name = "NAME")]
    pub confirm: Option<String>,
}

/// Database engine
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum DatabaseEngine {
    Postgres,
    MariaDB,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

impl DatabasesCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            DatabasesCmd::Install(args) => install_cmd(args, global),
            DatabasesCmd::Create(args) => create_cmd(args, global),
            DatabasesCmd::List(args) => list_cmd(args, global),
            DatabasesCmd::Connection(args) => connection_cmd(args, global),
            DatabasesCmd::Backup(args) => backup_cmd(args, global),
            DatabasesCmd::Restore(args) => restore_cmd(args, global),
            DatabasesCmd::Drop(args) => drop_cmd(args, global),
        }
    }
}

fn install_cmd(args: InstallArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Installing database engine {:?}...", args.engine);
    }

    Err(HostctlError::Unsupported(
        "Database install not yet implemented (Phase 4)".to_string(),
    ))
}

fn create_cmd(args: CreateArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Creating database '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Database create not yet implemented (Phase 4)".to_string(),
    ))
}

fn list_cmd(args: ListArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Listing databases...");
    }

    Err(HostctlError::Unsupported(
        "Database list not yet implemented (Phase 4)".to_string(),
    ))
}

fn connection_cmd(args: ConnectionArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Connection info for database '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Database connection not yet implemented (Phase 4)".to_string(),
    ))
}

fn backup_cmd(args: BackupArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Backing up database '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Database backup not yet implemented (Phase 4)".to_string(),
    ))
}

fn restore_cmd(args: RestoreArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    // Confirmation check (CONST-13)
    if !global.yes && args.confirm.is_none() {
        return Err(HostctlError::confirmation_required(
            "Database restore requires --yes --confirm <name>",
        ));
    }

    if let Some(confirm) = &args.confirm {
        if confirm != &args.name {
            return Err(HostctlError::confirmation_required(
                "Confirmation name does not match database name",
            ));
        }
    }

    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Restoring database '{}' from '{}'...", args.name, args.file);
    }

    Err(HostctlError::Unsupported(
        "Database restore not yet implemented (Phase 4)".to_string(),
    ))
}

fn drop_cmd(args: DropArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    // Confirmation check (CONST-13)
    if !global.yes && args.confirm.is_none() {
        return Err(HostctlError::confirmation_required(
            "Database drop requires --yes --confirm <name>",
        ));
    }

    if let Some(confirm) = &args.confirm {
        if confirm != &args.name {
            return Err(HostctlError::confirmation_required(
                "Confirmation name does not match database name",
            ));
        }
    }

    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Dropping database '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Database drop not yet implemented (Phase 4)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_databases_cmd_variants() {
        let _ = DatabasesCmd::Install(InstallArgs { engine: DatabaseEngine::Postgres, version: None, memory: "256m".into(), cpus: 0.4 });
        let _ = DatabasesCmd::Create(CreateArgs { name: "test".into(), engine: DatabaseEngine::Postgres, app: None });
    }
}