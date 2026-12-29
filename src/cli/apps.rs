//! Apps commands: scan, list, status, deploy, rollback, remove, start, stop, restart, logs

use std::future::Future;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};

use crate::core::context::HostContext;
use crate::core::errors::{HostctlError, Result};
use crate::deploy::{ServiceDeployTiming, ServiceDeployer, StaticDeployer};
use crate::discovery::{validate_conflicts, DiscoveryManager};
use crate::networking::ports::load_ports;
use crate::registry::{build_registry, load_registry, registry_path, write_registry};
use crate::runtime::{RealContainerRuntimeCli, RealSystemdUserCli};

/// Apps management commands
#[derive(Debug, Subcommand)]
pub enum AppsCmd {
    /// Scan for apps in @statics and @web-services
    Scan(ScanArgs),

    /// List all discovered apps
    List(ListArgs),

    /// Show app status
    Status(StatusArgs),

    /// Deploy an app (static or service)
    Deploy(DeployArgs),

    /// Rollback to previous release
    Rollback(RollbackArgs),

    /// Remove an app (keeps data)
    Remove(RemoveArgs),

    /// Start a web service
    Start(StartArgs),

    /// Stop a web service
    Stop(StopArgs),

    /// Restart a web service
    Restart(RestartArgs),

    /// Show service logs
    Logs(LogsArgs),
}

/// Scan arguments
#[derive(Debug, Args)]
pub struct ScanArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// List arguments
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by type
    #[arg(long, value_enum)]
    pub type_filter: Option<AppTypeFilter>,

    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Status arguments
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// App name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Deploy arguments
#[derive(Debug, Args)]
pub struct DeployArgs {
    /// App name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Release tag/version (services: image tag; static: release id suffix)
    #[arg(long, value_name = "TAG", visible_alias = "release")]
    pub tag: Option<String>,

    /// Static bundle source directory or archive (.tar.gz/.tgz/.tar/.zip)
    #[arg(long, value_name = "PATH")]
    pub from: Option<PathBuf>,

    /// Force deploy even if health checks fail
    #[arg(long)]
    pub force: bool,
}

/// Rollback arguments
#[derive(Debug, Args)]
pub struct RollbackArgs {
    /// App name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Target release (default: previous)
    #[arg(long = "to", visible_alias = "target", value_name = "RELEASE")]
    pub target: Option<String>,
}

/// Remove arguments
#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// App name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Confirm removal (required with --yes)
    #[arg(long, value_name = "NAME")]
    pub confirm: Option<String>,
}

/// Start arguments
#[derive(Debug, Args)]
pub struct StartArgs {
    /// Service name
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// Stop arguments
#[derive(Debug, Args)]
pub struct StopArgs {
    /// Service name
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// Restart arguments
#[derive(Debug, Args)]
pub struct RestartArgs {
    /// Service name
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// Logs arguments
#[derive(Debug, Args)]
pub struct LogsArgs {
    /// Service name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Follow logs
    #[arg(short, long)]
    pub follow: bool,

    /// Number of lines to show
    #[arg(short, long, default_value = "100")]
    pub lines: usize,

    /// Since timestamp (e.g., "1h", "2024-01-01")
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

/// App type filter
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum AppTypeFilter {
    Static,
    Service,
    Mail,
    All,
}

impl AppsCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            AppsCmd::Scan(args) => scan_cmd(args, global),
            AppsCmd::List(args) => list_cmd(args, global),
            AppsCmd::Status(args) => status_cmd(args, global),
            AppsCmd::Deploy(args) => deploy_cmd(args, global),
            AppsCmd::Rollback(args) => rollback_cmd(args, global),
            AppsCmd::Remove(args) => remove_cmd(args, global),
            AppsCmd::Start(args) => start_cmd(args, global),
            AppsCmd::Stop(args) => stop_cmd(args, global),
            AppsCmd::Restart(args) => restart_cmd(args, global),
            AppsCmd::Logs(args) => logs_cmd(args, global),
        }
    }
}

/// Scan for apps, validate all manifests, and regenerate `@runtime/registry.json`.
fn scan_cmd(args: ScanArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    if matches!(args.format, OutputFormat::Yaml) {
        return Err(HostctlError::Unsupported(
            "YAML output is not supported; use --json".to_string(),
        ));
    }

    // SPEC-02.R1/R2: `scan` mutates registry under an exclusive lock;
    // `scan --dry-run` is read-only and takes a shared lock.
    let ctx = if global.dry_run {
        HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?
    } else {
        HostContext::new(global.root.as_deref(), global.lock_timeout)?
    };

    let discovered = DiscoveryManager::scan(&ctx.root)?;
    let ports = load_ports(&ctx.root)?;
    validate_conflicts(&discovered, ports.as_ref())?;
    let registry = build_registry(&ctx.root, &discovered, ports.as_ref())?;

    if !global.dry_run {
        write_registry(&ctx.root, &registry)?;
    }

    let json_output = global.json || matches!(args.format, OutputFormat::Json);
    if json_output {
        println!("{}", serde_json::to_string_pretty(&registry)?);
    } else if global.dry_run {
        println!(
            "DRY RUN: scanned {} network(s), {} database(s), {} static app(s), {} web service(s), {} mail server(s); registry not written",
            registry.networks.len(),
            registry.databases.len(),
            registry.statics.len(),
            registry.services.len(),
            registry.mail_servers.len()
        );
    } else {
        println!(
            "Scanned {} network(s), {} database(s), {} static app(s), {} web service(s), {} mail server(s)",
            registry.networks.len(),
            registry.databases.len(),
            registry.statics.len(),
            registry.services.len(),
            registry.mail_servers.len()
        );
        println!("Registry written to {}", registry_path(&ctx.root).display());
    }

    Ok(())
}

/// List registered static apps and web services with domains and enabled state.
fn list_cmd(args: ListArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    if matches!(args.format, OutputFormat::Yaml) {
        return Err(HostctlError::Unsupported(
            "YAML output is not supported; use --json".to_string(),
        ));
    }

    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;

    // Prefer the derived registry; if it has not been generated yet, compute an
    // equivalent read-only view from the manifests without mutating disk.
    let registry = match load_registry(&ctx.root) {
        Ok(registry) => registry,
        Err(HostctlError::NotFound(_)) => {
            let discovered = DiscoveryManager::scan(&ctx.root)?;
            let ports = load_ports(&ctx.root)?;
            validate_conflicts(&discovered, ports.as_ref())?;
            build_registry(&ctx.root, &discovered, ports.as_ref())?
        }
        Err(e) => return Err(e),
    };

    let show_statics = matches!(
        args.type_filter,
        None | Some(AppTypeFilter::Static) | Some(AppTypeFilter::All)
    );
    let show_services = matches!(
        args.type_filter,
        None | Some(AppTypeFilter::Service) | Some(AppTypeFilter::All)
    );
    let show_mail = matches!(
        args.type_filter,
        None | Some(AppTypeFilter::Mail) | Some(AppTypeFilter::All)
    );

    let json_output = global.json || matches!(args.format, OutputFormat::Json);
    if json_output {
        let statics = if show_statics {
            serde_json::to_value(&registry.statics)?
        } else {
            serde_json::json!([])
        };
        let services = if show_services {
            serde_json::to_value(&registry.services)?
        } else {
            serde_json::json!([])
        };
        let mail_servers = if show_mail {
            serde_json::to_value(&registry.mail_servers)?
        } else {
            serde_json::json!([])
        };
        let output = serde_json::json!({
            "statics": statics,
            "services": services,
            "mailServers": mail_servers,
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("{:<9} {:<24} {:<8} {}", "TYPE", "NAME", "ENABLED", "DOMAINS");
        let mut printed = false;
        if show_statics {
            for app in &registry.statics {
                println!(
                    "{:<9} {:<24} {:<8} {}",
                    "static",
                    app.name,
                    if app.enabled { "yes" } else { "no" },
                    app.domains.join(", ")
                );
                printed = true;
            }
        }
        if show_services {
            for svc in &registry.services {
                println!(
                    "{:<9} {:<24} {:<8} {}",
                    "service",
                    svc.name,
                    if svc.enabled { "yes" } else { "no" },
                    if svc.domains.is_empty() {
                        "(private)".to_string()
                    } else {
                        svc.domains.join(", ")
                    }
                );
                printed = true;
            }
        }
        if show_mail {
            for mail in &registry.mail_servers {
                println!(
                    "{:<9} {:<24} {:<8} {}",
                    "mail",
                    mail.name,
                    if mail.enabled { "yes" } else { "no" },
                    format!("{} (host: {})", mail.domains.join(", "), mail.hostname)
                );
                printed = true;
            }
        }
        if !printed {
            println!("No apps or services found.");
        }
    }

    Ok(())
}

/// Show app status
fn status_cmd(args: StatusArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let _ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Status for app '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Status not yet implemented (Phase 2)".to_string(),
    ))
}

fn refresh_registry(root: &Path) -> Result<()> {
    let discovered = DiscoveryManager::scan(root)?;
    let ports = load_ports(root)?;
    validate_conflicts(&discovered, ports.as_ref())?;
    let registry = build_registry(root, &discovered, ports.as_ref())?;
    write_registry(root, &registry)
}

fn block_on<F: Future>(future: F) -> Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HostctlError::io_error(format!("Failed to start async runtime: {}", e)))?;
    Ok(runtime.block_on(future))
}

async fn deploy_service_cli(
    root: PathBuf,
    config: crate::core::config::HostConfig,
    name: String,
    tag: Option<String>,
    dry_run: bool,
) -> Result<crate::deploy::ServiceDeployResult> {
    let runtime_desc = config.runtime.resolve();
    let runtime = RealContainerRuntimeCli::new(&runtime_desc);
    let systemd = RealSystemdUserCli::new();
    let systemd_dir = crate::database::timer::systemd_user_dir();
    ServiceDeployer::deploy(
        &root,
        &name,
        tag.as_deref(),
        &config,
        &runtime,
        &systemd,
        &systemd_dir,
        dry_run,
    )
    .await
}

async fn rollback_service_cli(
    root: PathBuf,
    config: crate::core::config::HostConfig,
    name: String,
    target: Option<String>,
    dry_run: bool,
) -> Result<crate::deploy::ServiceRollbackResult> {
    let runtime_desc = config.runtime.resolve();
    let runtime = RealContainerRuntimeCli::new(&runtime_desc);
    let systemd = RealSystemdUserCli::new();
    let systemd_dir = crate::database::timer::systemd_user_dir();
    let timing = ServiceDeployTiming::default();
    ServiceDeployer::rollback(
        &root,
        &name,
        target.as_deref(),
        &config,
        &runtime,
        &systemd,
        &systemd_dir,
        dry_run,
        &timing,
    )
    .await
}

/// Deploy app
fn deploy_cmd(args: DeployArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;

    let Some(from) = args.from.as_deref() else {
        let static_manifest = ctx.static_app_dir(&args.name).join("app.json");
        let service_manifest = ctx.web_service_dir(&args.name).join("app.json");
        if static_manifest.is_file() {
            return Err(HostctlError::validation(format!(
                "Static app '{}' requires --from <directory|archive>",
                args.name
            )));
        }
        if !service_manifest.is_file() {
            return Err(HostctlError::not_found(format!(
                "App '{}' not found under @statics or @web-services",
                args.name
            )));
        }

        // SPEC-03.R5 / SPEC-10 channel B: service image deploy with health
        // verification and automatic rollback.
        let root = ctx.root.clone();
        let config = ctx.config.clone();
        let name = args.name.clone();
        let tag = args.tag.clone();
        let deploy = block_on(deploy_service_cli(
            root,
            config,
            name,
            tag,
            global.dry_run,
        ))
        .and_then(|r| r);
        let result = match deploy {
            Ok(result) => {
                let _ = crate::security::audit::audit(
                    &ctx.root,
                    "cli",
                    "deploy",
                    &args.name,
                    if result.dry_run { "dry_run" } else { "ok" },
                );
                result
            }
            Err(err) => {
                let _ = crate::security::audit::audit(
                    &ctx.root,
                    "cli",
                    "deploy",
                    &args.name,
                    "failure",
                );
                return Err(err);
            }
        };

        if !result.dry_run {
            refresh_registry(&ctx.root)?;
        }

        if global.json {
            println!("{}", serde_json::to_string_pretty(&result)?);
        } else if result.dry_run {
            println!(
                "DRY RUN: would deploy service '{}' image '{}' (previous: {})",
                result.app,
                result.image,
                result.previous.as_deref().unwrap_or("none")
            );
        } else {
            println!(
                "Deployed service '{}' image '{}' (previous: {})",
                result.app,
                result.image,
                result.previous.as_deref().unwrap_or("none")
            );
        }
        return Ok(());
    };

    if args.force {
        // Static deploys have no health gate; --force is accepted for parity.
    }

    let result = StaticDeployer::deploy(
        &ctx.root,
        &args.name,
        from,
        args.tag.as_deref(),
        &ctx.config,
        global.dry_run,
    )?;

    if !result.dry_run {
        refresh_registry(&ctx.root)?;
    }

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.dry_run {
        println!(
            "DRY RUN: would deploy static app '{}' release '{}' (previous: {})",
            result.app,
            result.release,
            result.previous.as_deref().unwrap_or("none")
        );
    } else {
        println!(
            "Deployed static app '{}' release '{}' (previous: {})",
            result.app,
            result.release,
            result.previous.as_deref().unwrap_or("none")
        );
        if !result.pruned.is_empty() {
            println!("Pruned {} old release(s): {}", result.pruned.len(), result.pruned.join(", "));
        }
    }

    Ok(())
}

/// Rollback app
fn rollback_cmd(args: RollbackArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;

    let static_manifest = ctx.static_app_dir(&args.name).join("app.json");
    let service_manifest = ctx.web_service_dir(&args.name).join("app.json");
    if service_manifest.is_file() && !static_manifest.is_file() {
        let root = ctx.root.clone();
        let config = ctx.config.clone();
        let name = args.name.clone();
        let target = args.target.clone();
        let result = block_on(rollback_service_cli(
            root,
            config,
            name,
            target,
            global.dry_run,
        ))
        .and_then(|r| r);
        let result = match result {
            Ok(result) => {
                let _ = crate::security::audit::audit(
                    &ctx.root,
                    "cli",
                    "rollback",
                    &args.name,
                    if result.dry_run { "dry_run" } else { "ok" },
                );
                result
            }
            Err(err) => {
                let _ = crate::security::audit::audit(
                    &ctx.root,
                    "cli",
                    "rollback",
                    &args.name,
                    "failure",
                );
                return Err(err);
            }
        };
        if !result.dry_run {
            refresh_registry(&ctx.root)?;
        }
        if global.json {
            println!("{}", serde_json::to_string_pretty(&result)?);
        } else if result.dry_run {
            println!(
                "DRY RUN: would roll back service '{}' to '{}' (previous: {})",
                result.app,
                result.image,
                result.previous.as_deref().unwrap_or("none")
            );
        } else {
            println!(
                "Rolled back service '{}' to '{}' (previous: {})",
                result.app,
                result.image,
                result.previous.as_deref().unwrap_or("none")
            );
        }
        return Ok(());
    }

    let result = StaticDeployer::rollback_with_options(
        &ctx.root,
        &args.name,
        args.target.as_deref(),
        global.dry_run,
    )?;

    if !global.dry_run {
        refresh_registry(&ctx.root)?;
    }

    if global.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if global.dry_run {
        println!(
            "DRY RUN: would roll back static app '{}' from '{}' to '{}'",
            result.app,
            result.previous.as_deref().unwrap_or("none"),
            result.current
        );
    } else {
        println!(
            "Rolled back static app '{}' to release '{}' (previous: {})",
            result.app,
            result.current,
            result.previous.as_deref().unwrap_or("none")
        );
    }

    Ok(())
}

/// Remove app
fn remove_cmd(args: RemoveArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    // Confirmation check (CONST-13)
    if !global.yes && args.confirm.is_none() {
        return Err(HostctlError::confirmation_required(
            "App removal requires --yes --confirm <name>",
        ));
    }

    if let Some(confirm) = &args.confirm {
        if confirm != &args.name {
            return Err(HostctlError::confirmation_required(
                "Confirmation name does not match app name",
            ));
        }
    }

    let _ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Removing app '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Remove not yet implemented (Phase 2)".to_string(),
    ))
}

/// Start service
fn start_cmd(args: StartArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let _ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Starting service '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Start not yet implemented (Phase 2)".to_string(),
    ))
}

/// Stop service
fn stop_cmd(args: StopArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let _ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Stopping service '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Stop not yet implemented (Phase 2)".to_string(),
    ))
}

/// Restart service
fn restart_cmd(args: RestartArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let _ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Restarting service '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Restart not yet implemented (Phase 2)".to_string(),
    ))
}

/// Show service logs
fn logs_cmd(args: LogsArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let _ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Logs for service '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "Logs not yet implemented (Phase 2)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apps_cmd_variants() {
        // Just ensure all variants can be constructed
        let _ = AppsCmd::Scan(ScanArgs { format: OutputFormat::Table });
        let _ = AppsCmd::List(ListArgs { type_filter: None, format: OutputFormat::Table });
        let _ = AppsCmd::Status(StatusArgs { name: "test".into(), format: OutputFormat::Table });
    }
}