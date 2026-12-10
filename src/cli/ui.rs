//! Web UI management commands

use clap::{Args, Parser, Subcommand};
use crate::core::errors::{HostctlError, Result};

/// Web UI management commands
#[derive(Debug, Subcommand)]
pub enum UiCmd {
    /// Start the Web UI server (socket-activated)
    Serve(ServeArgs),

    /// Set admin password
    Password(PasswordArgs),

    /// Enable public exposure via Caddy
    EnablePublic(EnablePublicArgs),

    /// Disable public exposure
    DisablePublic(DisablePublicArgs),

    /// Manage CI/CD deploy tokens
    #[command(subcommand)]
    Token(TokenCmd),
}

/// Serve arguments
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Override idle timeout (seconds)
    #[arg(long)]
    pub idle_timeout: Option<u32>,
}

/// Password arguments
#[derive(Debug, Args)]
pub struct PasswordArgs {
    /// New password (if not provided, prompt interactively)
    #[arg(value_name = "PASSWORD")]
    pub password: Option<String>,
}

/// Enable public exposure arguments
#[derive(Debug, Args)]
pub struct EnablePublicArgs {
    /// Domain for public access
    #[arg(value_name = "DOMAIN")]
    pub domain: String,

    /// Allowed CIDRs (comma-separated)
    #[arg(long, value_name = "CIDRS")]
    pub allowed_cidrs: Option<String>,
}

/// Disable public exposure arguments
#[derive(Debug, Args)]
pub struct DisablePublicArgs {}

/// Token management commands
#[derive(Debug, Subcommand)]
pub enum TokenCmd {
    /// Create a new deploy token
    Create(CreateTokenArgs),

    /// List deploy tokens
    List(ListTokenArgs),

    /// Revoke a deploy token
    Revoke(RevokeTokenArgs),
}

/// Create token arguments
#[derive(Debug, Args)]
pub struct CreateTokenArgs {
    /// Token name/description
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Scopes (comma-separated: apps:deploy, apps:manage, infra:manage, db:manage)
    #[arg(long, value_name = "SCOPES")]
    pub scopes: String,

    /// Expiry in days (0 = never)
    #[arg(long, default_value = "0")]
    pub expiry_days: u32,
}

/// List token arguments
#[derive(Debug, Args)]
pub struct ListTokenArgs {
    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,
}

/// Revoke token arguments
#[derive(Debug, Args)]
pub struct RevokeTokenArgs {
    /// Token name or ID
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Confirm revocation
    #[arg(long, value_name = "NAME")]
    pub confirm: Option<String>,
}

/// Output format
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

impl UiCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            UiCmd::Serve(args) => serve_cmd(args, global),
            UiCmd::Password(args) => password_cmd(args, global),
            UiCmd::EnablePublic(args) => enable_public_cmd(args, global),
            UiCmd::DisablePublic(args) => disable_public_cmd(args, global),
            UiCmd::Token(cmd) => token_cmd(cmd, global),
        }
    }
}

fn serve_cmd(args: ServeArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Starting Web UI server...");
        println!("  Listen: {}", ctx.config.ui.listen);
        println!("  Idle timeout: {}s", args.idle_timeout.unwrap_or(ctx.config.ui.idle_timeout_secs));
    }

    Err(HostctlError::Unsupported(
        "UI serve not yet implemented (Phase 5)".to_string(),
    ))
}

fn password_cmd(args: PasswordArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Setting admin password...");
    }

    Err(HostctlError::Unsupported(
        "UI password not yet implemented (Phase 5)".to_string(),
    ))
}

fn enable_public_cmd(args: EnablePublicArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Enabling public exposure for domain '{}'...", args.domain);
    }

    Err(HostctlError::Unsupported(
        "UI enable-public not yet implemented (Phase 5)".to_string(),
    ))
}

fn disable_public_cmd(_args: DisablePublicArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Disabling public exposure...");
    }

    Err(HostctlError::Unsupported(
        "UI disable-public not yet implemented (Phase 5)".to_string(),
    ))
}

fn token_cmd(cmd: TokenCmd, global: crate::cli::GlobalFlags) -> Result<()> {
    match cmd {
        TokenCmd::Create(args) => create_token_cmd(args, global),
        TokenCmd::List(args) => list_token_cmd(args, global),
        TokenCmd::Revoke(args) => revoke_token_cmd(args, global),
    }
}

fn create_token_cmd(args: CreateTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Creating deploy token '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "UI token create not yet implemented (Phase 5)".to_string(),
    ))
}

fn list_token_cmd(args: ListTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = crate::core::context::HostContext::new_readonly(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Listing deploy tokens...");
    }

    Err(HostctlError::Unsupported(
        "UI token list not yet implemented (Phase 5)".to_string(),
    ))
}

fn revoke_token_cmd(args: RevokeTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    if !global.yes && args.confirm.is_none() {
        return Err(HostctlError::confirmation_required(
            "Token revocation requires --yes --confirm <name>",
        ));
    }

    if let Some(confirm) = &args.confirm {
        if confirm != &args.name {
            return Err(HostctlError::confirmation_required(
                "Confirmation name does not match token name",
            ));
        }
    }

    let ctx = crate::core::context::HostContext::new(
        global.root.as_deref(),
        global.lock_timeout,
    )?;

    if !global.json {
        println!("Revoking token '{}'...", args.name);
    }

    Err(HostctlError::Unsupported(
        "UI token revoke not yet implemented (Phase 5)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ui_cmd_variants() {
        let _ = UiCmd::Serve(ServeArgs { idle_timeout: None });
        let _ = UiCmd::Password(PasswordArgs { password: None });
    }
}