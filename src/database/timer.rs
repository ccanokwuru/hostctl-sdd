//! `systemd --user` backup timer generation and installation (SPEC-06.R10).

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::{ensure_dir_default, write_atomic};
use crate::manifest::DatabaseEngineManifest;

use super::quadlet::{build_managed_unit, service_name};

/// Timer unit name for an engine (`hostctl-db-backup-<engine>.timer`).
pub fn timer_unit_name(engine: &str) -> String {
    format!("hostctl-db-backup-{}.timer", engine)
}

/// Service unit name triggered by the backup timer.
pub fn backup_service_unit_name(engine: &str) -> String {
    format!("hostctl-db-backup-{}.service", engine)
}

/// Convert a standard 5-field cron expression into a systemd `OnCalendar`
/// expression. Supports the common wildcard/numeric/step forms used by
/// hostctl manifests (default `0 2 * * *`).
pub fn cron_to_on_calendar(cron: &str) -> Result<String> {
    let fields: Vec<&str> = cron.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(HostctlError::validation(format!(
            "Invalid backup.scheduleCron '{}': expected 5 fields",
            cron
        )));
    }
    let (minute, hour, dom, month, dow) =
        (fields[0], fields[1], fields[2], fields[3], fields[4]);

    let minute_part = calendar_field(minute, 0, 59, "minute")?;
    let hour_part = calendar_field(hour, 0, 23, "hour")?;
    let dom_part = if dom == "*" {
        "*".to_string()
    } else {
        validate_numeric_field(dom, 1, 31, "day-of-month")?
    };
    let month_part = if month == "*" {
        "*".to_string()
    } else {
        validate_numeric_field(month, 1, 12, "month")?
    };
    let dow_part = if dow == "*" {
        None
    } else {
        Some(validate_numeric_field(dow, 0, 7, "day-of-week")?)
    };

    let date_part = match dow_part {
        Some(dow) => format!("{}-{}-{}", month_part, dom_part, dow),
        None => format!("{}-{}-*", month_part, dom_part),
    };
    Ok(format!("{} {}:{}:00", date_part, hour_part, minute_part))
}

fn validate_numeric_field(field: &str, min: u32, max: u32, name: &str) -> Result<String> {
    let value: u32 = field.parse().map_err(|_| {
        HostctlError::validation(format!(
            "Unsupported cron {} field '{}' (expected a number or '*')",
            name, field
        ))
    })?;
    if value < min || value > max {
        return Err(HostctlError::validation(format!(
            "cron {} field '{}' out of range {}..={}",
            name, field, min, max
        )));
    }
    Ok(format!("{:02}", value))
}

fn calendar_field(field: &str, min: u32, max: u32, name: &str) -> Result<String> {
    if field == "*" {
        return Ok("*".to_string());
    }
    if let Some(step_str) = field.strip_prefix("*/") {
        let step: u32 = step_str.parse().map_err(|_| {
            HostctlError::validation(format!("Invalid cron {} step '{}'", name, field))
        })?;
        if step == 0 || step > max {
            return Err(HostctlError::validation(format!(
                "Invalid cron {} step '{}'",
                name, field
            )));
        }
        let width = if name == "hour" { 2 } else { 2 };
        return Ok(format!("{:0width$}/{}", min, step, width = width));
    }
    validate_numeric_field(field, min, max, name)
}

/// Render the backup service unit that invokes `hostctl db backup <engine>`.
pub fn render_backup_service(manifest: &DatabaseEngineManifest, hostctl_bin: &str) -> String {
    let engine = manifest.engine.as_str();
    let body = format!(
        "[Unit]\nDescription=hostctl database backup ({engine})\n\n[Service]\nType=oneshot\nExecStart={hostctl_bin} db backup {engine}\n",
        engine = engine,
        hostctl_bin = hostctl_bin
    );
    build_managed_unit(body.trim_end())
}

/// Render the backup timer unit for an engine manifest.
pub fn render_backup_timer(manifest: &DatabaseEngineManifest) -> Result<String> {
    let engine = manifest.engine.as_str();
    let schedule = cron_to_on_calendar(&manifest.backup.schedule_cron)?;
    let body = format!(
        "[Unit]\nDescription=hostctl scheduled database backups ({engine})\n\n[Timer]\nOnCalendar={schedule}\nPersistent=true\nUnit={service}\n\n[Install]\nWantedBy=timers.target",
        engine = engine,
        schedule = schedule,
        service = backup_service_unit_name(engine)
    );
    Ok(build_managed_unit(&body))
}

/// Resolve the user systemd unit directory (`~/.config/systemd/user`).
pub fn systemd_user_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("HOSTCTL_SYSTEMD_USER_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("systemd").join("user");
        }
    }
    home_dir().join(".config").join("systemd").join("user")
}

/// Resolve the rootless Podman Quadlet directory
/// (`~/.config/containers/systemd`).
pub fn quadlet_user_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("HOSTCTL_QUADLET_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg)
                .join("containers")
                .join("systemd");
        }
    }
    home_dir()
        .join(".config")
        .join("containers")
        .join("systemd")
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Result of writing backup timer/service units.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerInstallResult {
    pub timer_path: Option<String>,
    pub service_path: Option<String>,
    pub staging_paths: Vec<String>,
    pub unit: String,
}

/// Render + stage timer units under `@quadlet/timers/` and install them into
/// the user systemd directory. Does not call systemctl (caller does).
pub fn write_backup_units(
    root: &Path,
    manifest: &DatabaseEngineManifest,
    hostctl_bin: &str,
    dry_run: bool,
) -> Result<TimerInstallResult> {
    write_backup_units_to(
        root,
        manifest,
        hostctl_bin,
        &systemd_user_dir(),
        dry_run,
    )
}

/// Like [`write_backup_units`] but installs into an explicit systemd user
/// directory (used by tests and alternate prefixes).
pub fn write_backup_units_to(
    root: &Path,
    manifest: &DatabaseEngineManifest,
    hostctl_bin: &str,
    user_dir: &Path,
    dry_run: bool,
) -> Result<TimerInstallResult> {
    let engine = manifest.engine.as_str();
    let service_content = render_backup_service(manifest, hostctl_bin);
    let timer_content = render_backup_timer(manifest)?;
    let service_name = backup_service_unit_name(engine);
    let timer_name = timer_unit_name(engine);

    if dry_run {
        return Ok(TimerInstallResult {
            timer_path: None,
            service_path: None,
            staging_paths: Vec::new(),
            unit: timer_name,
        });
    }

    let staging_dir = root.join("@quadlet/timers");
    ensure_dir_default(&staging_dir)?;
    let staging_timer = staging_dir.join(&timer_name);
    let staging_service = staging_dir.join(&service_name);
    write_atomic(&staging_timer, timer_content.as_bytes())?;
    write_atomic(&staging_service, service_content.as_bytes())?;

    ensure_dir_default(user_dir)?;
    let timer_path = user_dir.join(&timer_name);
    let service_path = user_dir.join(&service_name);
    write_atomic(&timer_path, timer_content.as_bytes())?;
    write_atomic(&service_path, service_content.as_bytes())?;

    Ok(TimerInstallResult {
        timer_path: Some(timer_path.to_string_lossy().into_owned()),
        service_path: Some(service_path.to_string_lossy().into_owned()),
        staging_paths: vec![
            staging_timer.to_string_lossy().into_owned(),
            staging_service.to_string_lossy().into_owned(),
        ],
        unit: timer_name,
    })
}

/// Uninstall backup timer/service files for an engine (best effort).
pub fn remove_backup_units(root: &Path, engine: &str) -> Result<()> {
    let names = [timer_unit_name(engine), backup_service_unit_name(engine)];
    for name in &names {
        let staged = root.join("@quadlet/timers").join(name);
        if staged.exists() {
            let _ = fs::remove_file(&staged);
        }
        let installed = systemd_user_dir().join(name);
        if installed.exists() {
            let _ = fs::remove_file(&installed);
        }
    }
    Ok(())
}

/// Engine service unit name used by `db install`.
pub fn engine_service_name(manifest: &DatabaseEngineManifest) -> String {
    service_name(manifest.engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::postgres;

    #[test]
    fn default_cron_converts_to_on_calendar() {
        assert_eq!(cron_to_on_calendar("0 2 * * *").unwrap(), "*-*-* 02:00:00");
        assert_eq!(
            cron_to_on_calendar("30 4 * * *").unwrap(),
            "*-*-* 04:30:00"
        );
        assert!(cron_to_on_calendar("not a cron").is_err());
    }

    #[test]
    fn timer_and_service_render_spec_names_and_command() {
        let manifest = postgres::default_manifest();
        let timer = render_backup_timer(&manifest).unwrap();
        assert!(timer.contains("OnCalendar=*-*-* 02:00:00"));
        assert!(timer.contains("Unit=hostctl-db-backup-postgres.service"));
        assert!(timer.contains("Persistent=true"));
        assert!(timer.contains("WantedBy=timers.target"));

        let service = render_backup_service(&manifest, "/usr/local/bin/hostctl");
        assert!(service.contains("ExecStart=/usr/local/bin/hostctl db backup postgres"));
        assert!(service.contains("Type=oneshot"));
        assert_eq!(timer_unit_name("postgres"), "hostctl-db-backup-postgres.timer");
    }

    #[test]
    fn write_backup_units_stagings_and_uses_temp_user_dir() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().join("root");
        let user_dir = temp.path().join("systemd-user");
        let manifest = postgres::default_manifest();
        let result = write_backup_units_to(&root, &manifest, "hostctl", &user_dir, false).unwrap();
        assert!(root
            .join("@quadlet/timers/hostctl-db-backup-postgres.timer")
            .is_file());
        assert!(user_dir.join("hostctl-db-backup-postgres.timer").is_file());
        assert!(user_dir.join("hostctl-db-backup-postgres.service").is_file());
        assert!(result.timer_path.is_some());
    }
}
