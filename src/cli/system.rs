//! System management commands: init, doctor, sync

use clap::{Args, Subcommand};
use std::path::Path;

use crate::core::config::{ensure_host_config, HostConfig, NetworkManifest};
use crate::core::context::HostContext;
use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir, write_atomic, DEFAULT_DIR_MODE, SECRET_DIR_MODE};
use crate::runtime::{Runtime, RuntimeKind};

/// System management commands
#[derive(Debug, Subcommand)]
pub enum SystemCmd {
    /// Initialize hostctl directory structure and default configuration
    Init(InitArgs),

    /// Check VPS prerequisites
    Doctor(DoctorArgs),

    /// Reconcile desired state with actual state
    Sync(SyncArgs),
}

/// Arguments for `hostctl init`
#[derive(Debug, Args)]
pub struct InitArgs {
    /// ACME email for Let's Encrypt certificates
    #[arg(long, value_name = "EMAIL")]
    pub email: Option<String>,

    /// Force re-initialization (overwrite existing config)
    #[arg(long)]
    pub force: bool,
}

/// Arguments for `hostctl doctor`
#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Show detailed output for each check
    #[arg(long)]
    pub verbose: bool,
}

/// Arguments for `hostctl sync`
#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Only show what would be done
    #[arg(long)]
    pub dry_run: bool,
}

impl SystemCmd {
    pub fn run(self, global: crate::cli::GlobalFlags) -> Result<()> {
        match self {
            SystemCmd::Init(args) => init_cmd(args, global),
            SystemCmd::Doctor(args) => doctor_cmd(args, global),
            SystemCmd::Sync(args) => sync_cmd(args, global),
        }
    }
}

/// Default networks to create
fn default_networks() -> Vec<NetworkManifest> {
    vec![
        NetworkManifest {
            schema_version: 1,
            name: "public-web".to_string(),
            driver: "bridge".to_string(),
            internal: false,
            enabled: true,
        },
        NetworkManifest {
            schema_version: 1,
            name: "database".to_string(),
            driver: "bridge".to_string(),
            internal: true,
            enabled: true,
        },
        NetworkManifest {
            schema_version: 1,
            name: "internal".to_string(),
            driver: "bridge".to_string(),
            internal: true,
            enabled: true,
        },
    ]
}

/// Base Caddyfile template per SPEC-04 section 1.
const BASE_CADDYFILE_HEADER: &str = "# hostctl base Caddyfile\n# This file is managed by hostctl - do not edit directly\n\n{\n    email {$ACME_EMAIL}\n    admin localhost:2019\n";
const CADDY_STAGING_DIRECTIVE: &str =
    "    acme_ca https://acme-staging-v02.api.letsencrypt.org/directory\n";
const BASE_CADDYFILE_FOOTER: &str = "}\n\nimport /etc/caddy/generated/*.caddy\n";

fn render_base_caddyfile(config: &HostConfig) -> String {
    let mut content = String::from(BASE_CADDYFILE_HEADER);
    if config.acme_staging {
        content.push_str(CADDY_STAGING_DIRECTIVE);
    }
    content.push_str(BASE_CADDYFILE_FOOTER);
    content
}

/// Result of initializing a hostctl root (shared by CLI `init` and Web UI).
#[derive(Debug, Clone)]
pub struct InitOutcome {
    /// ACME email in the initialized (or preserved) host config.
    pub acme_email: String,
    /// Systemd user unit files written by initialization.
    pub ui_units: Vec<std::path::PathBuf>,
}

/// Initialize hostctl directory structure, default networks, host config,
/// base Caddyfile, and socket-activated Web UI units.
///
/// Shared by `hostctl init` and `POST /system/init`.
pub fn initialize_root(root: &Path, email: Option<String>, force: bool) -> Result<InitOutcome> {
    initialize_root_with_units_dir(root, email, force, None)
}

/// Like [`initialize_root`], but writes the Web UI systemd units to an
/// optional explicit directory (used by the Web UI test harness).
pub fn initialize_root_with_units_dir(
    root: &Path,
    email: Option<String>,
    force: bool,
    units_dir: Option<&Path>,
) -> Result<InitOutcome> {
    // Check if already initialized
    let config_path = root.join("@config/host.json");
    if config_path.exists() && !force {
        return Err(HostctlError::already_exists(format!(
            "Already initialized at {} (use --force to reinitialize)",
            root.display()
        )));
    }

    // Create directory structure
    create_directory_structure(root)?;

    // Create default networks
    create_default_networks(root, force)?;

    // Create default host.json first so the base Caddyfile reflects ACME
    // staging configuration (SPEC-04.R1).
    let config = ensure_host_config(root, email)?;

    // Create base Caddyfile
    create_base_caddyfile(root, &config, force)?;

    // Install socket-activated Web UI systemd user units (SPEC-11).
    let ui_units = crate::cli::ui::install_systemd_units_in(root, &config, units_dir)?;

    Ok(InitOutcome {
        acme_email: config.acme_email,
        ui_units,
    })
}

/// Initialize hostctl directory structure
fn init_cmd(args: InitArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let root = crate::core::config::resolve_hostctl_root(global.root.as_deref())?;

    if !global.json {
        println!("Initializing hostctl at {}", root.display());
    }

    let outcome = initialize_root(&root, args.email, args.force)?;

    if !global.json {
        println!("✓ Created directory structure");
        println!("✓ Created default networks (public-web, database, internal)");
        println!("✓ Created base Caddyfile");
        println!("✓ Created host.json (ACME email: {})", outcome.acme_email);
        println!();
        println!("Next steps:");
        println!("  1. Review and edit {}", root.join("@config/host.json").display());
        println!("  2. Run 'hostctl doctor' to verify VPS prerequisites");
        println!("  3. Add apps with 'hostctl apps scan' or create manifests manually");
        for unit in &outcome.ui_units {
            println!("     Installed systemd unit: {}", unit.display());
        }
    }

    Ok(())
}

/// Create the full directory tree per 01-ARCHITECTURE.md
fn create_directory_structure(root: &Path) -> Result<()> {
    let dirs = vec![
        // Top-level resource directories
        ("@statics", DEFAULT_DIR_MODE),
        ("@web-services", DEFAULT_DIR_MODE),
        ("@extensions", DEFAULT_DIR_MODE),
        ("@infrastructure/databases", DEFAULT_DIR_MODE),
        ("@infrastructure/mail", DEFAULT_DIR_MODE),
        ("@networks", DEFAULT_DIR_MODE),
        // Config directories
        ("@config", DEFAULT_DIR_MODE),
        ("@config/generated", DEFAULT_DIR_MODE),
        ("@config/auth", SECRET_DIR_MODE),
        // Data directories
        ("@data/caddy", DEFAULT_DIR_MODE),
        ("@data/caddy-config", DEFAULT_DIR_MODE),
        ("@data/postgres", DEFAULT_DIR_MODE),
        ("@data/mariadb", DEFAULT_DIR_MODE),
        ("@data/backups/postgres", DEFAULT_DIR_MODE),
        ("@data/backups/mariadb", DEFAULT_DIR_MODE),
        ("@data/mail", DEFAULT_DIR_MODE),
        // Runtime directories
        ("@runtime/locks", SECRET_DIR_MODE),
        // Native systemd unit staging directories
        ("@units/networks", DEFAULT_DIR_MODE),
        ("@units/volumes", DEFAULT_DIR_MODE),
        ("@units/services", DEFAULT_DIR_MODE),
        ("@units/mail", DEFAULT_DIR_MODE),
        // Bin directory
        ("bin", DEFAULT_DIR_MODE),
    ];

    for (path, mode) in dirs {
        let full_path = root.join(path);
        ensure_dir(&full_path, mode)?;
    }

    Ok(())
}

/// Create default network manifests
fn create_default_networks(root: &Path, force: bool) -> Result<()> {
    let networks_dir = root.join("@networks");

    for network in default_networks() {
        let path = networks_dir.join(format!("{}.json", network.name));
        if !path.exists() || force {
            let content = serde_json::to_vec_pretty(&network)?;
            write_atomic(&path, &content)?;
        }
    }

    Ok(())
}

/// Create base Caddyfile
fn create_base_caddyfile(root: &Path, config: &HostConfig, force: bool) -> Result<()> {
    let caddyfile_path = root.join("@config/Caddyfile");

    if !caddyfile_path.exists() || force {
        let content = render_base_caddyfile(config);
        write_atomic(&caddyfile_path, content.as_bytes())?;
    }

    Ok(())
}

/// Run all VPS prerequisite checks without mutating anything.
///
/// Shared by `hostctl doctor` and `GET /system`.
pub fn run_doctor_checks(root: &Path) -> Vec<CheckResult> {
    let mut checks = Vec::new();
    let config = crate::core::config::load_host_config(root).unwrap_or_default();
    let runtime = config.runtime.resolve();

    // 1. Configured OCI runtime available and supported version
    checks.push(CheckResult::new(
        &format!("OCI runtime ({}) available", runtime.binary()),
        check_runtime_version(&runtime),
    ));

    // 2. systemd --user unit management (all runtimes)
    checks.push(CheckResult::new(
        "systemd --user units available",
        check_systemd_user(),
    ));

    // 3. Systemd linger for deploy user
    checks.push(CheckResult::new(
        "Systemd linger enabled",
        check_systemd_linger(),
    ));

    // 4. Unprivileged ports 25/80/443 (Caddy + UwUMail SMTP)
    checks.push(CheckResult::new(
        "Unprivileged ports 25/80/443 (net.ipv4.ip_unprivileged_port_start <= 25)",
        check_unprivileged_port(),
    ));

    // 5. Swap >= 1GB
    checks.push(CheckResult::new(
        "Swap >= 1GB",
        check_swap(),
    ));

    // 6. Disk space > 20% free or > 5GB
    checks.push(CheckResult::new(
        "Disk space (> 20% free or > 5GB)",
        check_disk_space(),
    ));

    // 7. Journald cap
    checks.push(CheckResult::new(
        "Journald SystemMaxUse=100M",
        check_journald_cap(),
    ));

    // 8. UFW firewall rules
    checks.push(CheckResult::new(
        "UFW firewall (22,80,443,25,465,587,993,4190 allow; 5432,3306,9090 deny)",
        check_ufw_rules(),
    ));

    checks
}

/// Run VPS prerequisite checks
fn doctor_cmd(args: DoctorArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let root = crate::core::config::resolve_hostctl_root(global.root.as_deref())?;
    let checks = run_doctor_checks(&root);

    // Output results
    let all_passed = checks.iter().all(|c| c.passed);

    if global.json {
        let output = serde_json::json!({
            "checks": checks,
            "all_passed": all_passed
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("hostctl doctor - VPS Prerequisite Checks");
        println!("========================================");
        println!();

        for check in &checks {
            let status = if check.passed { "✓ PASS" } else { "✗ FAIL" };
            println!("{}  {}", status, check.name);
            if args.verbose || !check.passed {
                if let Some(details) = &check.details {
                    println!("    {}", details);
                }
            }
        }
        println!();

        if all_passed {
            println!("All checks passed! ✓");
        } else {
            println!("Some checks failed. Please address the issues above. ✗");
        }
    }

    if !all_passed {
        return Err(HostctlError::GeneralError(anyhow::anyhow!(
            "One or more prerequisite checks failed"
        )));
    }

    Ok(())
}

/// Check result structure
#[derive(Debug, Clone, serde::Serialize)]
pub struct CheckResult {
    pub name: String,
    pub passed: bool,
    pub details: Option<String>,
}

impl CheckResult {
    fn new(name: &str, result: Result<(bool, Option<String>)>) -> Self {
        match result {
            Ok((passed, details)) => Self {
                name: name.to_string(),
                passed,
                details,
            },
            Err(e) => Self {
                name: name.to_string(),
                passed: false,
                details: Some(format!("Check error: {}", e)),
            },
        }
    }
}

/// Check that the configured OCI runtime binary is available and recent enough.
fn check_runtime_version(runtime: &Runtime) -> Result<(bool, Option<String>)> {
    let output = std::process::Command::new(runtime.binary())
        .arg("--version")
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let first_line = text.lines().next().unwrap_or("").trim().to_string();
            let version = first_line.split_whitespace().find(|token| {
                token
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
                    && token.contains('.')
            });
            let Some(version) = version else {
                return Ok((
                    false,
                    Some(format!(
                        "Could not parse {} version from: {}",
                        runtime.kind.as_str(),
                        first_line
                    )),
                ));
            };
            let mut nums = version
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|s| s.parse::<u32>().ok());
            let major = nums.next().unwrap_or(0);
            let minor = nums.next().unwrap_or(0);
            let (min_major, min_minor) = match runtime.kind {
                RuntimeKind::Podman => (4, 9),
                RuntimeKind::Docker => (20, 10),
            };
            let passed = major > min_major || (major == min_major && minor >= min_minor);
            Ok((
                passed,
                Some(format!(
                    "{}{} (requires {}.{} or newer)",
                    first_line,
                    if passed { "" } else { " - too old" },
                    min_major,
                    min_minor
                )),
            ))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "{} command failed: {}",
                runtime.binary(),
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((
            false,
            Some(format!("{} not found in PATH", runtime.binary())),
        )),
    }
}

/// Check that `systemctl --user` can manage native systemd user units.
fn check_systemd_user() -> Result<(bool, Option<String>)> {
    let output = std::process::Command::new("systemctl")
        .args(["--user", "list-unit-files", "--no-pager"])
        .output();

    match output {
        Ok(out) if out.status.success() => Ok((
            true,
            Some(
                "systemd --user works; units installed in ~/.config/systemd/user/".to_string(),
            ),
        )),
        Ok(out) => Ok((
            false,
            Some(format!(
                "systemd --user not available: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("systemctl not found".to_string()))),
    }
}

/// Check systemd linger
fn check_systemd_linger() -> Result<(bool, Option<String>)> {
    // Get current user
    let user = std::env::var("USER").unwrap_or_else(|_| "deploy".to_string());

    let output = std::process::Command::new("loginctl")
        .args(["show-user", &user, "--property=Linger", "--value"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let linger = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let enabled = linger == "yes";
            Ok((
                enabled,
                Some(format!("User '{}' linger: {}", user, linger)),
            ))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "loginctl failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("loginctl not found".to_string()))),
    }
}

/// Check unprivileged port 80
fn check_unprivileged_port() -> Result<(bool, Option<String>)> {
    let output = std::process::Command::new("sysctl")
        .args(["net.ipv4.ip_unprivileged_port_start"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let output_str = String::from_utf8_lossy(&out.stdout);
            if let Some(value_str) = output_str.split('=').nth(1) {
                let value = value_str.trim().parse::<u32>().unwrap_or(1024);
                let passed = value <= 25;
                return Ok((
                    passed,
                    Some(format!("net.ipv4.ip_unprivileged_port_start = {}", value)),
                ));
            }
            Ok((false, Some("Could not parse sysctl output".to_string())))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "sysctl failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("sysctl not found".to_string()))),
    }
}

/// Check swap
fn check_swap() -> Result<(bool, Option<String>)> {
    let output = std::process::Command::new("swapon")
        .args(["--show=SIZE", "--bytes", "--noheadings"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let output_str = String::from_utf8_lossy(&out.stdout);
            let total_swap: u64 = output_str
                .lines()
                .filter_map(|l| l.trim().parse::<u64>().ok())
                .sum();

            let swap_gb = total_swap as f64 / 1_073_741_824.0;
            let passed = total_swap >= 1_073_741_824; // 1GB

            Ok((
                passed,
                Some(format!("Total swap: {:.1} GB", swap_gb)),
            ))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "swapon failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("swapon not found".to_string()))),
    }
}

/// Check disk space
fn check_disk_space() -> Result<(bool, Option<String>)> {
    // Check root filesystem
    let output = std::process::Command::new("df")
        .args(["/", "--output=pcent,avail", "-B1"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let output_str = String::from_utf8_lossy(&out.stdout);
            let lines: Vec<&str> = output_str.lines().collect();
            if lines.len() >= 2 {
                let parts: Vec<&str> = lines[1].split_whitespace().collect();
                if parts.len() >= 2 {
                    let pcent_str = parts[0].trim_end_matches('%');
                    let avail_bytes = parts[1].parse::<u64>().unwrap_or(0);

                    let used_pcent = pcent_str.parse::<u32>().unwrap_or(100);
                    let free_pcent = 100 - used_pcent;
                    let avail_gb = avail_bytes as f64 / 1_073_741_824.0;

                    let passed = free_pcent > 20 || avail_bytes > 5_368_709_120; // >5GB

                    return Ok((
                        passed,
                        Some(format!(
                            "Root FS: {}% free, {:.1} GB available",
                            free_pcent, avail_gb
                        )),
                    ));
                }
            }
            Ok((false, Some("Could not parse df output".to_string())))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "df failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("df not found".to_string()))),
    }
}

/// Check journald cap
fn check_journald_cap() -> Result<(bool, Option<String>)> {
    let conf_path = Path::new("/etc/systemd/journald.conf");
    if !conf_path.exists() {
        return Ok((false, Some("journald.conf not found".to_string())));
    }

    let content = std::fs::read_to_string(conf_path)?;
    let has_cap = content.lines().any(|line| {
        let line = line.trim();
        line.starts_with("SystemMaxUse=") && line.contains("100M")
    });

    Ok((
        has_cap,
        Some(if has_cap {
            "SystemMaxUse=100M configured".to_string()
        } else {
            "SystemMaxUse=100M not found in journald.conf".to_string()
        }),
    ))
}

/// Check UFW rules
fn check_ufw_rules() -> Result<(bool, Option<String>)> {
    let output = std::process::Command::new("ufw")
        .args(["status", "numbered"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let output_str = String::from_utf8_lossy(&out.stdout);

            // Check required rules
            let has_22 = output_str.contains("22") && output_str.contains("ALLOW");
            let has_80 = output_str.contains("80") && output_str.contains("ALLOW");
            let has_443 = output_str.contains("443") && output_str.contains("ALLOW");
            let has_25 = output_str.contains("25") && output_str.contains("ALLOW");
            let has_465 = output_str.contains("465") && output_str.contains("ALLOW");
            let has_587 = output_str.contains("587") && output_str.contains("ALLOW");
            let has_993 = output_str.contains("993") && output_str.contains("ALLOW");
            let has_4190 = output_str.contains("4190") && output_str.contains("ALLOW");

            // Check denied ports
            let deny_5432 = output_str.contains("5432") && output_str.contains("DENY");
            let deny_3306 = output_str.contains("3306") && output_str.contains("DENY");
            let deny_9090 = output_str.contains("9090") && output_str.contains("DENY");

            let passed = has_22
                && has_80
                && has_443
                && has_25
                && has_465
                && has_587
                && has_993
                && has_4190
                && deny_5432
                && deny_3306
                && deny_9090;

            let mut details = Vec::new();
            if has_22 {
                details.push("22/tcp ALLOW");
            }
            if has_80 {
                details.push("80/tcp ALLOW");
            }
            if has_443 {
                details.push("443/tcp ALLOW");
            }
            if has_25 {
                details.push("25/tcp ALLOW");
            }
            if has_465 {
                details.push("465/tcp ALLOW");
            }
            if has_587 {
                details.push("587/tcp ALLOW");
            }
            if has_993 {
                details.push("993/tcp ALLOW");
            }
            if has_4190 {
                details.push("4190/tcp ALLOW");
            }
            if deny_5432 {
                details.push("5432 DENY");
            }
            if deny_3306 {
                details.push("3306 DENY");
            }
            if deny_9090 {
                details.push("9090 DENY");
            }

            Ok((passed, Some(details.join(", "))))
        }
        Ok(out) => Ok((
            false,
            Some(format!(
                "ufw status failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )),
        )),
        Err(_) => Ok((false, Some("ufw not found or not active".to_string()))),
    }
}

/// Sync command: reconcile desired manifests into registry, staged routes,
/// native runtime systemd units and (when available) reload Caddy.
fn sync_cmd(args: SyncArgs, global: crate::cli::GlobalFlags) -> Result<()> {
    let dry_run = args.dry_run || global.dry_run;
    if dry_run {
        let root = crate::core::config::resolve_hostctl_root(global.root.as_deref())?;
        let discovered = crate::discovery::DiscoveryManager::scan(&root)?;
        if global.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "dryRun": true,
                    "networks": discovered.networks.len(),
                    "databases": discovered.databases.len(),
                    "statics": discovered.statics.len(),
                    "services": discovered.services.len(),
                    "mailServers": discovered.mail_servers.len(),
                }))?
            );
        } else {
            println!(
                "DRY RUN: would reconcile {} network(s), {} database engine(s), {} static app(s), {} service(s), {} mail server(s)",
                discovered.networks.len(),
                discovered.databases.len(),
                discovered.statics.len(),
                discovered.services.len(),
                discovered.mail_servers.len()
            );
        }
        return Ok(());
    }

    let ctx = HostContext::new(global.root.as_deref(), global.lock_timeout)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HostctlError::io_error(format!("Failed to start async runtime: {}", e)))?;
    let summary = runtime.block_on(crate::web::sync::sync_root(&ctx.root, true))?;

    if global.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!(
            "Synced: {} network(s), {} database engine(s), {} static app(s), {} service(s), {} mail server(s)",
            summary.networks, summary.databases, summary.statics, summary.services, summary.mail_servers
        );
        if summary.caddy_reloaded {
            println!("Routes validated and Caddy reloaded.");
        }
        if let Some(err) = &summary.caddy_error {
            eprintln!("Caddy reload failed: {}", err);
        }
    }

    if let Some(err) = summary.caddy_error {
        return Err(HostctlError::caddy_reload_failed(err));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_create_directory_structure() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        create_directory_structure(root).unwrap();

        // Verify key directories exist
        assert!(root.join("@statics").is_dir());
        assert!(root.join("@web-services").is_dir());
        assert!(root.join("@networks").is_dir());
        assert!(root.join("@config").is_dir());
        assert!(root.join("@config/generated").is_dir());
        assert!(root.join("@config/auth").is_dir());
        assert!(root.join("@data/caddy").is_dir());
        assert!(root.join("@runtime/locks").is_dir());
        assert!(root.join("@units/networks").is_dir());
        assert!(root.join("bin").is_dir());
    }

    #[test]
    fn test_default_networks() {
        let networks = default_networks();
        assert_eq!(networks.len(), 3);

        let names: Vec<&str> = networks.iter().map(|n| n.name.as_str()).collect();
        assert!(names.contains(&"public-web"));
        assert!(names.contains(&"database"));
        assert!(names.contains(&"internal"));

        // Check internal flag
        let public_web = networks.iter().find(|n| n.name == "public-web").unwrap();
        assert!(!public_web.internal);

        let database = networks.iter().find(|n| n.name == "database").unwrap();
        assert!(database.internal);
    }

    #[test]
    fn test_base_caddyfile_matches_spec04() {
        let config = HostConfig::default();
        let default = render_base_caddyfile(&config);
        assert!(default.contains("email {$ACME_EMAIL}"));
        assert!(default.contains("admin localhost:2019"));
        assert!(default.contains("import /etc/caddy/generated/*.caddy"));
        assert!(!default.contains("acme_ca"));
        assert!(!default.contains("@config/generated"));

        let mut staging = config;
        staging.acme_staging = true;
        let staged = render_base_caddyfile(&staging);
        assert!(staged.contains(
            "acme_ca https://acme-staging-v02.api.letsencrypt.org/directory"
        ));
    }
}