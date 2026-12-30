//! Askama SSR template view models (SPEC-08.R3, ADR-003).
//!
//! Templates are type-checked at compile time; no client-side build step is
//! required and no external CDN is referenced.

use askama::Template;

use super::assets::AssetUrls;
use super::metrics::{HealthCard, MetricsView};

/// Shared layout data available to every authenticated page.
#[derive(Debug, Clone)]
pub struct Layout {
    pub assets: AssetUrls,
    pub csrf: String,
    pub username: String,
    pub active: &'static str,
    pub no_users: bool,
}

#[derive(Debug, Clone)]
pub struct StaticRow {
    pub name: String,
    pub enabled: bool,
    pub domains: String,
}

#[derive(Debug, Clone)]
pub struct ServiceRow {
    pub name: String,
    pub enabled: bool,
    pub domains: String,
    pub image: String,
}

#[derive(Debug, Clone)]
pub struct ReleaseRow {
    pub id: String,
    pub current: bool,
}

/// Flattened app view-model used by `app_detail.html`.
#[derive(Debug, Clone)]
pub struct AppView {
    pub name: String,
    pub kind_label: String,
    pub enabled: String,
    pub domains: String,
    pub static_app: bool,
    pub root: String,
    pub index: String,
    pub www_redirect: String,
    pub spa: bool,
    pub compression: bool,
    pub image: String,
    pub internal_port: u16,
    pub memory: String,
    pub cpus: String,
    pub health_path: String,
    pub env_file: String,
}

#[derive(Debug, Clone)]
pub struct EnvRow {
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct NetworkRow {
    pub name: String,
    pub driver: String,
    pub internal: bool,
    pub enabled: bool,
    pub default: bool,
    pub members: String,
}

#[derive(Debug, Clone)]
pub struct EngineRow {
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub image: String,
}

#[derive(Debug, Clone)]
pub struct DbRow {
    pub app: String,
    pub engine: String,
    pub db_name: String,
    pub username: String,
    pub created_at: String,
    pub host: String,
    pub port: u16,
    pub password_masked: String,
    pub url_masked: String,
}

#[derive(Debug, Clone)]
pub struct DoctorCheckRow {
    pub name: String,
    pub passed: bool,
    pub details: String,
}

#[derive(Debug, Clone)]
pub struct MailRow {
    pub name: String,
    pub enabled: bool,
    pub hostname: String,
    pub domains: String,
    pub engine: String,
    pub image: String,
    pub tls_mode: String,
    pub managesieve: bool,
    pub trusted_proxies: String,
}

#[derive(Debug, Clone)]
pub struct ExtensionRow {
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub kind: String,
    pub description: String,
    pub image: String,
    pub internal_port: u16,
    pub protocol: String,
    pub networks: String,
}

#[derive(Debug, Clone)]
pub struct BackupRow {
    pub engine: String,
    pub file: String,
}

#[derive(Debug, Clone)]
pub struct TokenRow {
    pub id: String,
    pub label: String,
    pub scopes: String,
    pub created_at: String,
    pub last_used_at: String,
}

#[derive(Template)]
#[template(path = "login.html")]
pub struct LoginTemplate {
    pub assets: AssetUrls,
    pub error: Option<String>,
    pub no_users: bool,
    pub username: String,
    pub next: String,
}

#[derive(Template)]
#[template(path = "metrics_partial.html")]
pub struct MetricsPartialTemplate {
    pub layout: Layout,
    pub metrics: MetricsView,
}

#[derive(Template)]
#[template(path = "dashboard.html")]
pub struct DashboardTemplate {
    pub layout: Layout,
    pub metrics: MetricsView,
    pub services: Vec<HealthCard>,
    pub databases: Vec<HealthCard>,
    pub mail_servers: Vec<HealthCard>,
    pub caddy: HealthCard,
    pub error: Option<String>,
}

#[derive(Template)]
#[template(path = "apps_list.html")]
pub struct AppsListTemplate {
    pub layout: Layout,
    pub statics: Vec<StaticRow>,
    pub services: Vec<ServiceRow>,
    pub error: Option<String>,
    pub flash: Option<String>,
}

#[derive(Template)]
#[template(path = "app_new.html")]
pub struct AppNewTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub kind: String,
    pub name: String,
    pub enabled: String,
    pub domains: String,
    pub env: String,
    pub root: String,
    pub index: String,
    pub www_redirect: String,
    pub spa: bool,
    pub compression: bool,
    pub headers: String,
    pub subpaths: String,
    pub image: String,
    pub internal_port: u16,
    pub websocket: bool,
    pub networks: String,
    pub database_engine: String,
    pub database_name: String,
    pub health_path: String,
    pub health_interval_secs: u32,
    pub health_timeout_secs: u32,
    pub health_startup_timeout_secs: u32,
    pub memory: String,
    pub cpus: String,
    pub publish_host_port: bool,
    pub publish_bind: String,
    pub env_file: String,
}

#[derive(Template)]
#[template(path = "app_detail.html")]
pub struct AppDetailTemplate {
    pub layout: Layout,
    pub app: AppView,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub current_release: String,
    pub releases: Vec<ReleaseRow>,
}

#[derive(Template)]
#[template(path = "env_editor.html")]
pub struct EnvEditorTemplate {
    pub layout: Layout,
    pub app_name: String,
    pub entries: Vec<EnvRow>,
    pub raw: String,
    pub error: Option<String>,
    pub flash: Option<String>,
}

#[derive(Template)]
#[template(path = "routes.html")]
pub struct RoutesTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub matches_active: bool,
    pub validation_status: String,
    pub compiled: String,
    pub active: String,
}

#[derive(Template)]
#[template(path = "system.html")]
pub struct SystemTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub checks: Vec<DoctorCheckRow>,
    pub all_passed: bool,
    pub initialized: bool,
    pub acme_email: String,
    pub init_email: String,
    pub init_force: bool,
}

#[derive(Template)]
#[template(path = "mail.html")]
pub struct MailTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub mail_servers: Vec<MailRow>,
    pub form_name: String,
    pub form_hostname: String,
    pub form_domains: String,
    pub form_image: String,
    pub form_tls_mode: String,
    pub form_managesieve: String,
    pub form_trusted_proxies: String,
    pub form_dry_run: bool,
}

#[derive(Template)]
#[template(path = "extensions.html")]
pub struct ExtensionsTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub extensions: Vec<ExtensionRow>,
    pub form_extension: String,
    pub form_name: String,
    pub form_domains: String,
    pub form_image: String,
    pub form_dry_run: bool,
}

#[derive(Template)]
#[template(path = "networks.html")]
pub struct NetworksTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub networks: Vec<NetworkRow>,
}

#[derive(Template)]
#[template(path = "databases.html")]
pub struct DatabasesTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub engines: Vec<EngineRow>,
    pub databases: Vec<DbRow>,
    pub backups: Vec<BackupRow>,
}

#[derive(Template)]
#[template(path = "settings.html")]
pub struct SettingsTemplate {
    pub layout: Layout,
    pub error: Option<String>,
    pub flash: Option<String>,
    pub acme_email: String,
    pub acme_staging: bool,
    pub caddy_image: String,
    pub caddy_memory_limit: String,
    pub release_retention: u32,
    pub static_retention: u32,
    pub max_upload_mb: u32,
    pub idle_timeout_secs: u32,
    pub session_ttl_secs: u32,
    pub public_enabled: bool,
    pub public_domain: String,
    pub public_allowed_cidrs: String,
    pub setup_panel_url: String,
    pub setup_deploy_token_set: bool,
    pub setup_ssh_host: String,
    pub setup_ssh_user: String,
    pub setup_ssh_key_set: bool,
    pub setup_hostctl_user: String,
    pub setup_hostctl_root: String,
    pub setup_runtime: String,
    pub setup_version: String,
    pub setup_rust_log: String,
    pub tokens: Vec<TokenRow>,
    pub new_token: Option<String>,
}

#[derive(Template)]
#[template(path = "setup.html")]
pub struct SetupTemplate {
    pub assets: AssetUrls,
    pub error: Option<String>,
    pub username: String,
    pub csrf: String,
}
