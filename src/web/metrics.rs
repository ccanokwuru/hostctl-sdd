//! Host metrics and health-card collection for the dashboard.

use std::path::Path;
use std::process::Command;

use serde::Serialize;

use crate::core::config::HostConfig;
use crate::database::{list_engine_manifests, DatabaseEngine};
use crate::discovery::DiscoveryManager;
use crate::runtime::{runtime_env_vars, systemd_unit_status, Runtime};

/// Template-friendly metrics snapshot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MetricsView {
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub ram_pct: u32,
    pub swap_used_mb: u64,
    pub swap_total_mb: u64,
    pub swap_pct: u32,
    pub cpu_pct: u32,
    pub disk_used_gb: String,
    pub disk_total_gb: String,
    pub disk_pct: u32,
    pub containers_running: u64,
    pub containers_total: u64,
    pub warning: String,
}

/// Health/status card for services, databases, and Caddy.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HealthCard {
    pub name: String,
    pub status: String,
    pub detail: String,
}

fn pct(used: u64, total: u64) -> u32 {
    if total == 0 {
        0
    } else {
        ((used as u128 * 100) / total as u128).min(100) as u32
    }
}

fn read_meminfo() -> Option<(u64, u64, u64, u64)> {
    let content = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let key = match parts.next() {
            Some(k) => k.trim_end_matches(':'),
            None => continue,
        };
        let value = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        match key {
            "MemTotal" => mem_total = value,
            "MemAvailable" => mem_avail = value,
            "SwapTotal" => swap_total = value,
            "SwapFree" => swap_free = value,
            _ => {}
        }
    }
    Some((
        mem_total / 1024,
        mem_avail.min(mem_total) / 1024,
        swap_total / 1024,
        swap_free.min(swap_total) / 1024,
    ))
}

fn cpu_percent() -> u32 {
    let Ok(content) = std::fs::read_to_string("/proc/stat") else {
        return 0;
    };
    let Some(line) = content.lines().next() else {
        return 0;
    };
    if !line.starts_with("cpu ") {
        return 0;
    }
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if values.len() < 4 {
        return 0;
    }
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    let total: u64 = values.iter().sum();
    if total == 0 {
        return 0;
    }
    (((total.saturating_sub(idle)) * 100) / total) as u32
}

fn disk_usage() -> (String, String, u32) {
    let output = Command::new("df").args(["-Pk", "/"]).output();
    let Ok(output) = output else {
        return ("0.0".to_string(), "0.0".to_string(), 0);
    };
    if !output.status.success() {
        return ("0.0".to_string(), "0.0".to_string(), 0);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let _header = lines.next();
    let Some(row) = lines.next() else {
        return ("0.0".to_string(), "0.0".to_string(), 0);
    };
    let cols: Vec<&str> = row.split_whitespace().collect();
    if cols.len() < 5 {
        return ("0.0".to_string(), "0.0".to_string(), 0);
    }
    let total_kb: u64 = cols[1].parse().unwrap_or(0);
    let used_kb: u64 = cols[2].parse().unwrap_or(0);
    let pct: u32 = cols[4].trim_end_matches('%').parse().unwrap_or(0);
    let gb = 1024.0 * 1024.0;
    (
        format!("{:.1}", used_kb as f64 / gb),
        format!("{:.1}", total_kb as f64 / gb),
        pct,
    )
}

fn container_counts(runtime: &Runtime) -> (u64, u64) {
    let mut cmd = Command::new(runtime.binary());
    for (key, value) in runtime_env_vars(runtime) {
        cmd.env(key, value);
    }
    let output = cmd.args(["ps", "--all", "--format", "json"]).output();
    let Ok(output) = output else {
        return (0, 0);
    };
    if !output.status.success() {
        return (0, 0);
    }
    let entries: Vec<serde_json::Value> =
        crate::runtime::parse_json_or_ndjson(&output.stdout);
    let total = entries.len() as u64;
    let running = entries
        .iter()
        .filter(|entry| {
            entry
                .get("State")
                .or_else(|| entry.get("state"))
                .or_else(|| entry.get("Status"))
                .or_else(|| entry.get("status"))
                .and_then(|s| s.as_str())
                .map(|s| s.eq_ignore_ascii_case("running"))
                .unwrap_or(false)
        })
        .count() as u64;
    (running, total)
}

/// Collect host metrics (blocking; call from `spawn_blocking`).
pub fn collect_metrics(runtime: &Runtime) -> MetricsView {
    let mut view = MetricsView::default();
    if let Some((total, avail, swap_total, swap_free)) = read_meminfo() {
        view.ram_total_mb = total;
        view.ram_used_mb = total.saturating_sub(avail);
        view.ram_pct = pct(view.ram_used_mb, total);
        view.swap_total_mb = swap_total;
        view.swap_used_mb = swap_total.saturating_sub(swap_free);
        view.swap_pct = pct(view.swap_used_mb, swap_total);
    }
    view.cpu_pct = cpu_percent();
    let (disk_used, disk_total, disk_pct) = disk_usage();
    view.disk_used_gb = disk_used;
    view.disk_total_gb = disk_total;
    view.disk_pct = disk_pct;
    let (running, total) = container_counts(runtime);
    view.containers_running = running;
    view.containers_total = total;

    let mut warnings: Vec<String> = Vec::new();
    if view.disk_pct >= 80 {
        warnings.push(format!("Root disk usage is {}% (>= 80%)", view.disk_pct));
    }
    if view.ram_total_mb > 0 && view.ram_pct >= 85 {
        warnings.push(format!("Memory usage is {}% (>= 85%)", view.ram_pct));
    }
    if view.swap_total_mb > 0 && view.swap_pct >= 85 {
        warnings.push(format!("Swap usage is {}% (>= 85%)", view.swap_pct));
    }
    // SPEC-11.R2: warn when memory+swap combined exceeds 85%.
    let combined_total = view.ram_total_mb + view.swap_total_mb;
    let combined_used = view.ram_used_mb + view.swap_used_mb;
    if combined_total > 0 && pct(combined_used, combined_total) >= 85 && warnings.is_empty() {
        warnings.push(format!(
            "Memory+swap usage is {}% (>= 85%)",
            pct(combined_used, combined_total)
        ));
    }
    view.warning = warnings.join("; ");
    view
}

/// Collect dashboard service/database/Caddy health cards.
pub fn collect_health_cards(
    root: &Path,
    host: &HostConfig,
) -> (Vec<HealthCard>, Vec<HealthCard>, HealthCard) {
    let mut services = Vec::new();
    if let Ok(discovered) = DiscoveryManager::scan(root) {
        for svc in discovered.services {
            let unit = format!("hostctl-svc-{}.service", svc.base.name);
            let status = systemd_unit_status(&unit);
            let detail = if svc.domains.is_empty() {
                "(private)".to_string()
            } else {
                svc.domains.join(", ")
            };
            services.push(HealthCard {
                name: svc.base.name,
                status,
                detail,
            });
        }
    }

    let mut databases = Vec::new();
    if let Ok(manifests) = list_engine_manifests(root) {
        for manifest in manifests {
            let status = if manifest.base.enabled {
                systemd_unit_status(&format!("hostctl-db-{}.service", manifest.engine.as_str()))
            } else {
                "disabled".to_string()
            };
            databases.push(HealthCard {
                name: manifest.engine.as_str().to_string(),
                status,
                detail: format!("{} · network {}", manifest.image, manifest.network),
            });
        }
    }

    let caddy_status = systemd_unit_status("hostctl-caddy.service");
    let caddy_detail = format!(
        "public UI: {}; listen {}",
        if host.ui.public_exposure.enabled {
            host.ui
                .public_exposure
                .domain
                .clone()
                .unwrap_or_else(|| "enabled".to_string())
        } else {
            "disabled".to_string()
        },
        host.ui.listen
    );
    let caddy = HealthCard {
        name: "caddy".to_string(),
        status: caddy_status,
        detail: caddy_detail,
    };

    (services, databases, caddy)
}

/// Collect dashboard health cards for mail server workloads (`SPEC-12`).
pub fn collect_mail_cards(root: &Path) -> Vec<HealthCard> {
    let mut mail_servers = Vec::new();
    if let Ok(discovered) = DiscoveryManager::scan(root) {
        for mail in discovered.mail_servers {
            let status = if mail.base.enabled {
                systemd_unit_status(&format!("hostctl-mail-{}.service", mail.base.name))
            } else {
                "disabled".to_string()
            };
            mail_servers.push(HealthCard {
                name: mail.base.name.clone(),
                status,
                detail: format!("{} ({})", mail.hostname, mail.domains.join(", ")),
            });
        }
    }
    mail_servers
}

/// Engine string -> enum helper re-used by handlers.
pub fn parse_engine(engine: &str) -> Option<DatabaseEngine> {
    match engine {
        "postgres" => Some(DatabaseEngine::Postgres),
        "mariadb" => Some(DatabaseEngine::MariaDB),
        _ => None,
    }
}
