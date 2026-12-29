//! Database management commands (`hostctl db *`, SPEC-06, SPEC-07).

use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::Result;
use crate::database::backup::{backup_engine, restore_engine};
use crate::database::guard::validate_confirmation;
use crate::database::install::{install_engine, InstallOptions};
use crate::database::provision::{
    connection_info, create_app_database, drop_app_database, list_inventory, ProvisionOptions,
};
use crate::database::runtime::RealDatabaseRuntime;
use crate::database::load_engine_manifest;
use crate::manifest::DatabaseEngine;

/// Database management commands.
#[derive(Debug, Subcommand)]
pub enum DbCmd {
    /// Install & start an optional global database engine + backup timer
    Install(InstallArgs),

    /// Provision an isolated database and least-privilege role for an app
    Create(CreateArgs),

    /// List installed engines and provisioned application databases
    List(ListArgs),

    /// Show an application database connection string (masked by default)
    Connection(ConnectionArgs),

    /// Run a compressed backup with retention pruning and external hook
    Backup(BackupArgs),

    /// Take a safety snapshot and restore an engine backup (destructive)
    Restore(RestoreArgs),

    /// Drop an application database and role (destructive)
    Drop(DropArgs),
}

/// Engine selector for CLI arguments (maps to manifest `DatabaseEngine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum EngineArg {
    #[value(name = "postgres")]
    Postgres,
    #[value(name = "mariadb")]
    MariaDB,
}

impl EngineArg {
    pub fn to_engine(self) -> DatabaseEngine {
        match self {
            EngineArg::Postgres => DatabaseEngine::Postgres,
            EngineArg::MariaDB => DatabaseEngine::MariaDB,
        }
    }
}

/// `db install` arguments.
#[derive(Debug, Args)]
pub struct InstallArgs {
    /// Database engine to install
    #[arg(value_enum, value_name = "ENGINE")]
    pub engine: EngineArg,

    /// Allow a second engine on a low-RAM host (< 1536 MB, SPEC-06.R3)
    #[arg(long)]
    pub force: bool,
}

/// `db create` arguments.
#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Application name owning the database
    #[arg(value_name = "APP")]
    pub app: String,

    /// Database engine
    #[arg(long, value_enum, value_name = "ENGINE")]
    pub engine: EngineArg,

    /// Explicit database name (default: `<app>_db`)
    #[arg(long, value_name = "DB_NAME")]
    pub db: Option<String>,

    /// Write DATABASE_URL into @web-services/<app>/deployment.env (0600)
    #[arg(long)]
    pub write_env: bool,
}

/// `db list` arguments.
#[derive(Debug, Args)]
pub struct ListArgs {}

/// `db connection` arguments.
#[derive(Debug, Args)]
pub struct ConnectionArgs {
    /// Application name
    #[arg(value_name = "APP")]
    pub app: String,

    /// Show the plaintext password instead of masking it
    #[arg(long)]
    pub show_secret: bool,
}

/// `db backup` arguments.
#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Database engine
    #[arg(value_enum, value_name = "ENGINE")]
    pub engine: EngineArg,
}

/// `db restore` arguments.
#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// Database engine
    #[arg(value_enum, value_name = "ENGINE")]
    pub engine: EngineArg,

    /// Compressed backup file (.sql.gz)
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// Confirm restore (must equal `<engine>`; requires --yes)
    #[arg(long, value_name = "ENGINE")]
    pub confirm: Option<String>,
}

/// `db drop` arguments.
#[derive(Debug, Args)]
pub struct DropArgs {
    /// Application name
    #[arg(value_name = "APP")]
    pub app: String,

    /// Database engine
    #[arg(long, value_enum, value_name = "ENGINE")]
    pub engine: EngineArg,

    /// Confirm drop (must equal `<app>`; requires --yes)
    #[arg(long, value_name = "APP")]
    pub confirm: Option<String>,
}

impl DbCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            DbCmd::Install(args) => install_cmd(args, global),
            DbCmd::Create(args) => create_cmd(args, global),
            DbCmd::List(args) => list_cmd(args, global),
            DbCmd::Connection(args) => connection_cmd(args, global),
            DbCmd::Backup(args) => backup_cmd(args, global),
            DbCmd::Restore(args) => restore_cmd(args, global),
            DbCmd::Drop(args) => drop_cmd(args, global),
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
    let runtime = RealDatabaseRuntime::new(ctx.runtime());
    let options = InstallOptions {
        force: args.force,
        dry_run: global.dry_run,
        hostctl_bin: std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "hostctl".to_string()),
    };
    let result = install_engine(
        &ctx.root,
        &ctx.config,
        args.engine.to_engine(),
        &runtime,
        &options,
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would install database engine '{}' ({}) and start {} with backup timer",
            result.engine.as_str(),
            result.image,
            result.unit
        );
    } else {
        println!(
            "Installed database engine '{}' ({}) and started {}",
            result.engine.as_str(),
            result.image,
            result.unit
        );
        if let Some(timer) = &result.timer {
            println!("Backup timer installed: {}", timer.unit);
        }
        if let Some(warning) = &result.warning {
            eprintln!("Warning: {}", warning);
        }
    }
    Ok(())
}

fn create_cmd(args: CreateArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = context_for(&global)?;
    let runtime = RealDatabaseRuntime::new(ctx.runtime());
    let result = create_app_database(
        &ctx.root,
        &args.app,
        args.engine.to_engine(),
        &runtime,
        &ProvisionOptions {
            db_name: args.db,
            write_env: args.write_env,
            dry_run: global.dry_run,
        },
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would provision database '{}' and role '{}' on {} for app '{}'",
            result.db_name,
            result.username,
            result.engine.as_str(),
            result.app
        );
    } else {
        println!(
            "Provisioned database '{}' and role '{}' on {} for app '{}'",
            result.db_name,
            result.username,
            result.engine.as_str(),
            result.app
        );
        println!("Connection: {}", result.url);
        if let Some(env) = &result.env_written {
            println!("Wrote DATABASE_URL to {}", env);
        }
    }
    Ok(())
}

fn list_cmd(_args: ListArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let inventory = list_inventory(&ctx.root)?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&inventory)?);
    } else {
        if inventory.engines.is_empty() {
            println!("No database engines installed.");
        } else {
            println!("Engines:");
            println!(
                "{:<10} {:<8} {:<8} {:<10} {}",
                "ENGINE", "VERSION", "ENABLED", "NETWORK", "IMAGE"
            );
            for engine in &inventory.engines {
                println!(
                    "{:<10} {:<8} {:<8} {:<10} {}",
                    engine.engine.as_str(),
                    engine.version,
                    if engine.enabled { "yes" } else { "no" },
                    engine.network,
                    engine.image
                );
            }
        }

        if inventory.databases.is_empty() {
            println!("No application databases provisioned.");
        } else {
            println!();
            println!("Application databases:");
            println!(
                "{:<20} {:<10} {:<24} {:<24} {}",
                "APP", "ENGINE", "DATABASE", "USERNAME", "CREATED"
            );
            for db in &inventory.databases {
                println!(
                    "{:<20} {:<10} {:<24} {:<24} {}",
                    db.app,
                    db.engine.as_str(),
                    db.db_name,
                    db.username,
                    db.created_at
                );
            }
        }
    }
    Ok(())
}

fn connection_cmd(args: ConnectionArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let info = connection_info(&ctx.root, &args.app, args.show_secret)?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        println!("App:      {}", info.app);
        println!("Engine:   {}", info.engine.as_str());
        println!("Host:     {}", info.host);
        println!("Port:     {}", info.port);
        println!("Database: {}", info.database);
        println!("Username: {}", info.username);
        println!("Password: {}", info.password);
        println!("URL:      {}", info.url);
        if info.masked {
            println!("(password masked; pass --show-secret to reveal)");
        }
    }
    Ok(())
}

fn backup_cmd(args: BackupArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = context_for(&global)?;
    let runtime = RealDatabaseRuntime::new(ctx.runtime());
    let engine = args.engine.to_engine();
    let manifest = load_engine_manifest(&ctx.root, engine)?;
    let result = backup_engine(
        &ctx.root,
        &ctx.config,
        &manifest,
        &runtime,
        global.dry_run,
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!("DRY RUN: would back up {} to {}", result.engine, result.file);
    } else {
        println!(
            "Backed up {} to {} ({} bytes)",
            result.engine, result.file, result.bytes
        );
        if !result.pruned.is_empty() {
            println!(
                "Pruned {} old backup(s): {}",
                result.pruned.len(),
                result.pruned.join(", ")
            );
        }
        if result.external_hook_invoked {
            println!("External backup hook invoked.");
        }
    }
    Ok(())
}

fn restore_cmd(args: RestoreArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let engine = args.engine.to_engine();
    // CONST-13: mandatory destructive confirmation gate (exit code 8).
    validate_confirmation(
        global.yes,
        args.confirm.as_deref(),
        engine.as_str(),
        &format!("db restore {}", engine.as_str()),
    )?;

    let ctx = context_for(&global)?;
    let runtime = RealDatabaseRuntime::new(ctx.runtime());
    let manifest = load_engine_manifest(&ctx.root, engine)?;
    let result = restore_engine(
        &ctx.root,
        &ctx.config,
        &manifest,
        &runtime,
        &args.file,
        global.dry_run,
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would restore {} from {} (safety snapshot would be {})",
            result.engine, result.restored_from, result.safety_snapshot
        );
    } else {
        println!(
            "Restored {} from {}",
            result.engine, result.restored_from
        );
        println!("Pre-restore safety snapshot: {}", result.safety_snapshot);
    }
    Ok(())
}

fn drop_cmd(args: DropArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let engine = args.engine.to_engine();
    // CONST-13: mandatory destructive confirmation gate (exit code 8).
    validate_confirmation(
        global.yes,
        args.confirm.as_deref(),
        &args.app,
        &format!("db drop {}", args.app),
    )?;

    let ctx = context_for(&global)?;
    let runtime = RealDatabaseRuntime::new(ctx.runtime());
    let result = drop_app_database(
        &ctx.root,
        &args.app,
        engine,
        global.yes,
        args.confirm.as_deref(),
        &runtime,
        global.dry_run,
    )?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would drop database '{}' and role '{}' for app '{}'",
            result.db_name, result.username, result.app
        );
    } else {
        println!(
            "Dropped database '{}' and role '{}' for app '{}'",
            result.db_name, result.username, result.app
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_arg_maps_to_manifest_engines() {
        assert_eq!(EngineArg::Postgres.to_engine(), DatabaseEngine::Postgres);
        assert_eq!(EngineArg::MariaDB.to_engine(), DatabaseEngine::MariaDB);
        assert_eq!(EngineArg::MariaDB.to_engine().as_str(), "mariadb");
    }

    #[test]
    fn destructive_commands_require_yes_and_matching_confirm_exit_8() {
        use clap::Parser;

        let invalid_invocations: Vec<Vec<&str>> = vec![
            vec!["hostctl", "db", "restore", "postgres", "/tmp/backup.sql.gz"],
            vec![
                "hostctl",
                "db",
                "restore",
                "postgres",
                "/tmp/backup.sql.gz",
                "--confirm",
                "postgres",
            ],
            vec![
                "hostctl",
                "--yes",
                "db",
                "restore",
                "postgres",
                "/tmp/backup.sql.gz",
                "--confirm",
                "mariadb",
            ],
            vec!["hostctl", "db", "drop", "api", "--engine", "postgres"],
            vec![
                "hostctl",
                "--yes",
                "db",
                "drop",
                "api",
                "--engine",
                "postgres",
                "--confirm",
                "other",
            ],
        ];

        for argv in invalid_invocations {
            let cli = crate::cli::Cli::try_parse_from(&argv).unwrap();
            let err = cli.run().unwrap_err();
            assert_eq!(
                err.exit_code(),
                8,
                "expected exit 8 for {:?}, got: {}",
                argv,
                err
            );
        }
    }

    #[test]
    fn cli_grammar_matches_spec07() {
        use clap::Parser;
        let cli = crate::cli::Cli::try_parse_from([
            "hostctl",
            "db",
            "install",
            "postgres",
            "--force",
        ])
        .unwrap();
        assert!(matches!(cli.command, crate::cli::Commands::Db(crate::cli::databases::DbCmd::Install(_))));

        let cli = crate::cli::Cli::try_parse_from([
            "hostctl",
            "db",
            "create",
            "api",
            "--engine",
            "mariadb",
            "--db",
            "custom_db",
            "--write-env",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Db(crate::cli::databases::DbCmd::Create(args)) => {
                assert_eq!(args.app, "api");
                assert_eq!(args.engine.to_engine(), DatabaseEngine::MariaDB);
                assert_eq!(args.db.as_deref(), Some("custom_db"));
                assert!(args.write_env);
            }
            other => panic!("unexpected command: {:?}", other),
        }

        let cli = crate::cli::Cli::try_parse_from([
            "hostctl",
            "db",
            "connection",
            "api",
            "--show-secret",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Db(crate::cli::databases::DbCmd::Connection(args)) => {
                assert_eq!(args.app, "api");
                assert!(args.show_secret);
            }
            other => panic!("unexpected command: {:?}", other),
        }

        let cli = crate::cli::Cli::try_parse_from([
            "hostctl",
            "--yes",
            "db",
            "restore",
            "postgres",
            "/tmp/backup.sql.gz",
            "--confirm",
            "postgres",
        ])
        .unwrap();
        assert!(cli.global.yes);
        match cli.command {
            crate::cli::Commands::Db(crate::cli::databases::DbCmd::Restore(args)) => {
                assert_eq!(args.engine.to_engine(), DatabaseEngine::Postgres);
                assert_eq!(args.confirm.as_deref(), Some("postgres"));
            }
            other => panic!("unexpected command: {:?}", other),
        }

        let cli = crate::cli::Cli::try_parse_from([
            "hostctl",
            "db",
            "drop",
            "api",
            "--engine",
            "postgres",
            "--yes",
            "--confirm",
            "api",
        ])
        .unwrap();
        assert!(cli.global.yes);
        match cli.command {
            crate::cli::Commands::Db(crate::cli::databases::DbCmd::Drop(args)) => {
                assert_eq!(args.app, "api");
                assert_eq!(args.engine.to_engine(), DatabaseEngine::Postgres);
            }
            other => panic!("unexpected command: {:?}", other),
        }
    }
}
