//! Web UI management commands (SPEC-07, SPEC-08, SPEC-09).

use std::io::{self, Read, Write};
use std::path::Path;

use clap::{Args, Subcommand};

use crate::core::config::{
    load_host_config, resolve_hostctl_root, save_host_config, HostConfig, PublicExposureConfig,
};
use crate::core::context::HostContext;
use crate::core::errors::{HostctlError, Result};
use crate::security::audit::audit;
use crate::security::auth::set_password;
use crate::security::tokens::{create_token, list_tokens, revoke_token, scopes_for_apps};

/// Web UI management commands
#[derive(Debug, Subcommand)]
pub enum UiCmd {
    /// Start the Web UI server (socket-activated via SD_LISTEN_FDS)
    Serve(ServeArgs),

    /// Set or rotate the Argon2id admin password
    Password(PasswordArgs),

    /// Enable public exposure via Caddy
    EnablePublic(EnablePublicArgs),

    /// Disable public exposure and revert to localhost/SSH tunnel only
    DisablePublic(DisablePublicArgs),

    /// Manage CI/CD deploy tokens
    #[command(subcommand)]
    Token(TokenCmd),
}

/// `ui serve` arguments
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Override listen address (127.0.0.1:<port>)
    #[arg(long, value_name = "ADDR")]
    pub listen: Option<String>,

    /// Override idle timeout in seconds (0 disables auto-shutdown)
    #[arg(long, value_name = "SECS")]
    pub idle_timeout: Option<u32>,
}

/// `ui password` arguments
#[derive(Debug, Args)]
pub struct PasswordArgs {
    /// Admin username to create or update
    #[arg(long, value_name = "USER", default_value = "admin")]
    pub username: String,

    /// Read the password from stdin instead of prompting
    #[arg(long)]
    pub password_stdin: bool,
}

/// `ui enable-public` arguments
#[derive(Debug, Args)]
pub struct EnablePublicArgs {
    /// Public FQDN for the Web UI
    #[arg(long, value_name = "FQDN")]
    pub domain: String,

    /// Allowed CIDR (repeatable; empty allows all)
    #[arg(long = "allow-cidr", value_name = "CIDR")]
    pub allow_cidr: Vec<String>,
}

/// `ui disable-public` arguments
#[derive(Debug, Args)]
pub struct DisablePublicArgs {}

/// Token management commands
#[derive(Debug, Subcommand)]
pub enum TokenCmd {
    /// Create a scoped CI/CD deploy token (plaintext printed once)
    Create(CreateTokenArgs),

    /// List CI/CD deploy tokens
    List(ListTokenArgs),

    /// Revoke a CI/CD deploy token by id
    Revoke(RevokeTokenArgs),
}

/// `ui token create` arguments
#[derive(Debug, Args)]
pub struct CreateTokenArgs {
    /// Token label
    #[arg(value_name = "LABEL")]
    pub label: String,

    /// Allowed apps (`*` for wildcard or comma-separated app names)
    #[arg(long, value_name = "APPS", default_value = "*")]
    pub apps: String,
}

/// `ui token list` arguments
#[derive(Debug, Args)]
pub struct ListTokenArgs {}

/// `ui token revoke` arguments
#[derive(Debug, Args)]
pub struct RevokeTokenArgs {
    /// Token id (or unique id prefix)
    #[arg(value_name = "ID")]
    pub id: String,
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
    // Do NOT hold a HostContext lock for the lifetime of the server: request
    // handlers acquire flock per mutation.
    let root = resolve_hostctl_root(global.root.as_deref())?;
    let config = load_host_config(&root)?;
    let listen = args.listen.unwrap_or_else(|| config.ui.listen.clone());
    crate::web::sync::validate_listen_addr(&listen)?;
    let idle_timeout = args
        .idle_timeout
        .unwrap_or(config.ui.idle_timeout_secs) as u64;

    let state = crate::web::state::AppState::new(root.clone(), &config)?;

    if !global.json {
        println!("Starting hostctl Web UI");
        println!("  Root:         {}", root.display());
        println!("  Listen:       {}", listen);
        println!(
            "  Idle timeout: {}",
            if idle_timeout == 0 {
                "disabled".to_string()
            } else {
                format!("{}s", idle_timeout)
            }
        );
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| HostctlError::io_error(format!("Failed to start async runtime: {}", e)))?;
    runtime.block_on(crate::web::serve(state, Some(listen), idle_timeout))
}

fn read_password(args: &PasswordArgs) -> Result<String> {
    if args.password_stdin {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| HostctlError::io_error(format!("Failed to read stdin: {}", e)))?;
        let first = buf
            .lines()
            .next()
            .unwrap_or("")
            .trim_end_matches('\r')
            .to_string();
        return Ok(first);
    }

    let read_line = |prompt: &str| -> Result<String> {
        print!("{}", prompt);
        io::stdout()
            .flush()
            .map_err(|e| HostctlError::io_error(format!("Failed to flush prompt: {}", e)))?;
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| HostctlError::io_error(format!("Failed to read password: {}", e)))?;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let first = read_line("New admin password: ")?;
    let second = read_line("Confirm password: ")?;
    if first != second {
        return Err(HostctlError::validation("Passwords do not match"));
    }
    Ok(first)
}

fn password_cmd(args: PasswordArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let password = read_password(&args)?;
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let result = set_password(&ctx.root, &args.username, &password);
    match &result {
        Ok(()) => {
            let _ = audit(
                &ctx.root,
                "cli",
                "ui.password",
                &args.username,
                "ok",
            );
        }
        Err(_) => {
            let _ = audit(
                &ctx.root,
                "cli",
                "ui.password",
                &args.username,
                "failure",
            );
        }
    }
    result?;

    if global.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "username": args.username,
                "updated": true,
            }))?
        );
    } else {
        println!(
            "Password set for admin user '{}' (Argon2id, stored in {})",
            args.username,
            crate::security::auth::users_path(&ctx.root).display()
        );
    }
    Ok(())
}

fn sync_routes_best_effort(root: &Path) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => return,
    };
    let root = root.to_path_buf();
    runtime.block_on(async move {
        if let Err(err) = crate::web::sync::sync_root(&root, false).await {
            tracing::warn!("route staging refresh failed: {}", err);
        }
    });
}

fn enable_public_cmd(args: EnablePublicArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let mut config = ctx.config.clone();
    config.ui.public_exposure = PublicExposureConfig {
        enabled: true,
        domain: Some(args.domain.trim().to_string()),
        allowed_cidrs: args
            .allow_cidr
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    };
    let result = config
        .validate()
        .and_then(|_| crate::web::sync::validate_config_conflicts(&ctx.root, &config))
        .and_then(|_| save_host_config(&ctx.root, &config));
    match &result {
        Ok(()) => {
            let _ = audit(
                &ctx.root,
                "cli",
                "ui.enable_public",
                args.domain.trim(),
                "ok",
            );
        }
        Err(_) => {
            let _ = audit(
                &ctx.root,
                "cli",
                "ui.enable_public",
                args.domain.trim(),
                "failure",
            );
        }
    }
    result?;
    sync_routes_best_effort(&ctx.root);

    if global.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "enabled": true,
                "domain": args.domain.trim(),
                "allowedCidrs": config.ui.public_exposure.allowed_cidrs,
            }))?
        );
    } else {
        println!(
            "Public Web UI exposure enabled for '{}'",
            args.domain.trim()
        );
        if !config.ui.public_exposure.allowed_cidrs.is_empty() {
            println!(
                "  Allowed CIDRs: {}",
                config.ui.public_exposure.allowed_cidrs.join(", ")
            );
        }
        println!("  Run `hostctl sync` (or reload routes in the UI) to apply Caddy routes.");
    }
    Ok(())
}

fn disable_public_cmd(_args: DisablePublicArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let mut config = ctx.config.clone();
    config.ui.public_exposure = PublicExposureConfig::default();
    let result = save_host_config(&ctx.root, &config);
    match &result {
        Ok(()) => {
            let _ = audit(&ctx.root, "cli", "ui.disable_public", "host.json", "ok");
        }
        Err(_) => {
            let _ = audit(
                &ctx.root,
                "cli",
                "ui.disable_public",
                "host.json",
                "failure",
            );
        }
    }
    result?;
    sync_routes_best_effort(&ctx.root);

    if global.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "enabled": false }))?
        );
    } else {
        println!("Public Web UI exposure disabled (localhost/SSH tunnel only)");
    }
    Ok(())
}

fn token_cmd(cmd: TokenCmd, global: crate::cli::GlobalFlags) -> Result<()> {
    match cmd {
        TokenCmd::Create(args) => create_token_cmd(args, global),
        TokenCmd::List(args) => list_token_cmd(args, global),
        TokenCmd::Revoke(args) => revoke_token_cmd(args, global),
    }
}

fn token_json(record: &crate::security::tokens::TokenRecord) -> serde_json::Value {
    serde_json::json!({
        "id": record.id,
        "label": record.label,
        "scopes": record.scopes,
        "createdAt": record.created_at,
        "lastUsedAt": record.last_used_at,
    })
}

fn create_token_cmd(args: CreateTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let scopes = scopes_for_apps(&args.apps)?;
    let result = create_token(&ctx.root, &args.label, scopes);
    match result {
        Ok((record, plaintext)) => {
            let _ = audit(&ctx.root, "cli", "token.create", &record.id, "ok");
            if global.json {
                let mut value = token_json(&record);
                value["token"] = serde_json::Value::String(plaintext);
                println!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                println!("Created deploy token '{}' ({})", record.label, record.id);
                println!("Scopes: {}", record.scopes.join(", "));
                println!("Token (shown once, store it securely):");
                println!("{}", plaintext);
            }
            Ok(())
        }
        Err(err) => {
            let _ = audit(&ctx.root, "cli", "token.create", &args.label, "failure");
            Err(err)
        }
    }
}

fn list_token_cmd(_args: ListTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new_readonly(global.root.as_deref(), global.lock_timeout)?;
    let tokens = list_tokens(&ctx.root)?;
    if global.json {
        let values: Vec<serde_json::Value> = tokens.iter().map(token_json).collect();
        println!("{}", serde_json::to_string_pretty(&values)?);
    } else if tokens.is_empty() {
        println!("No deploy tokens configured.");
    } else {
        println!("{:<24} {:<20} {:<28} {:<24} {}", "ID", "LABEL", "SCOPES", "CREATED", "LAST USED");
        for token in &tokens {
            println!(
                "{:<24} {:<20} {:<28} {:<24} {}",
                token.id,
                token.label,
                token.scopes.join(","),
                token.created_at,
                token.last_used_at.as_deref().unwrap_or("never")
            );
        }
    }
    Ok(())
}

fn revoke_token_cmd(args: RevokeTokenArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let result = revoke_token(&ctx.root, &args.id);
    match result {
        Ok(record) => {
            let _ = audit(&ctx.root, "cli", "token.revoke", &record.id, "ok");
            if global.json {
                println!("{}", serde_json::to_string_pretty(&token_json(&record))?);
            } else {
                println!("Revoked token '{}' ({})", record.label, record.id);
            }
            Ok(())
        }
        Err(err) => {
            let _ = audit(&ctx.root, "cli", "token.revoke", &args.id, "failure");
            Err(err)
        }
    }
}

/// Render the socket-activated Web UI systemd user units (SPEC-11).
pub fn render_ui_units(root: &Path, config: &HostConfig) -> (String, String) {
    let root_display = root.to_string_lossy().replace('\\', "/");
    let root_display = root_display.trim_end_matches('/');
    let bin = format!("{}/bin/hostctl", root_display);
    let socket = format!(
        "[Unit]\nDescription=hostctl Web UI Socket\n\n[Socket]\nListenStream={}\nNoDelay=true\n\n[Install]\nWantedBy=sockets.target\n",
        config.ui.listen
    );
    let service = format!(
        "[Unit]\nDescription=hostctl Web UI (on-demand)\nRequires=hostctl-ui.socket\n\n[Service]\nType=simple\nExecStart={} ui serve\nEnvironment=HOSTCTL_ROOT={}\nMemoryMax=32M\nRestart=no\n",
        bin,
        root_display
    );
    (socket, service)
}

/// Write `hostctl-ui.socket` and `hostctl-ui.service` to the user systemd
/// unit directory. On non-Unix hosts this is skipped unless
/// `HOSTCTL_SYSTEMD_USER_DIR` is explicitly set.
pub fn install_systemd_units(root: &Path, config: &HostConfig) -> Result<Vec<std::path::PathBuf>> {
    install_systemd_units_in(root, config, None)
}

/// Like [`install_systemd_units`], but allows callers (for example the Web UI
/// with an injected test directory) to override the target unit directory.
pub fn install_systemd_units_in(
    root: &Path,
    config: &HostConfig,
    dir_override: Option<&Path>,
) -> Result<Vec<std::path::PathBuf>> {
    let explicit_env = std::env::var("HOSTCTL_SYSTEMD_USER_DIR")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    if dir_override.is_none() && !cfg!(unix) && !explicit_env {
        return Ok(Vec::new());
    }
    let dir = match dir_override {
        Some(dir) => dir.to_path_buf(),
        None => crate::database::timer::systemd_user_dir(),
    };
    let (socket, service) = render_ui_units(root, config);
    let socket_path = dir.join("hostctl-ui.socket");
    let service_path = dir.join("hostctl-ui.service");
    crate::core::fs::write_atomic(&socket_path, socket.as_bytes())?;
    crate::core::fs::write_atomic(&service_path, service.as_bytes())?;
    Ok(vec![socket_path, service_path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ui_cmd_variants() {
        let _ = UiCmd::Serve(ServeArgs {
            listen: None,
            idle_timeout: None,
        });
        let _ = UiCmd::Password(PasswordArgs {
            username: "admin".to_string(),
            password_stdin: true,
        });
    }

    #[test]
    fn ui_grammar_matches_spec07() {
        use clap::Parser;

        crate::cli::Cli::try_parse_from([
            "hostctl",
            "ui",
            "serve",
            "--listen",
            "127.0.0.1:9191",
            "--idle-timeout",
            "0",
        ])
        .unwrap();
        crate::cli::Cli::try_parse_from([
            "hostctl",
            "ui",
            "password",
            "--username",
            "admin",
            "--password-stdin",
        ])
        .unwrap();
        crate::cli::Cli::try_parse_from([
            "hostctl",
            "ui",
            "enable-public",
            "--domain",
            "panel.example.com",
            "--allow-cidr",
            "203.0.113.0/24",
            "--allow-cidr",
            "198.51.100.0/24",
        ])
        .unwrap();
        crate::cli::Cli::try_parse_from(["hostctl", "ui", "disable-public"]).unwrap();
        crate::cli::Cli::try_parse_from([
            "hostctl",
            "ui",
            "token",
            "create",
            "ci",
            "--apps",
            "api,blog",
        ])
        .unwrap();
        crate::cli::Cli::try_parse_from(["hostctl", "ui", "token", "list"]).unwrap();
        crate::cli::Cli::try_parse_from(["hostctl", "ui", "token", "revoke", "abcd"]).unwrap();

        // Missing required grammar pieces must be rejected.
        assert!(crate::cli::Cli::try_parse_from([
            "hostctl", "ui", "enable-public"
        ])
        .is_err());
        assert!(crate::cli::Cli::try_parse_from([
            "hostctl", "ui", "token", "create"
        ])
        .is_err());
    }

    #[test]
    fn ui_units_contain_socket_activation_settings() {
        let config = HostConfig::default();
        let (socket, service) = render_ui_units(Path::new("/opt/host"), &config);
        assert!(socket.contains("ListenStream=127.0.0.1:9090"));
        assert!(socket.contains("WantedBy=sockets.target"));
        assert!(service.contains("Requires=hostctl-ui.socket"));
        assert!(service.contains("ExecStart=/opt/host/bin/hostctl ui serve"));
        assert!(service.contains("MemoryMax=32M"));
    }
}
