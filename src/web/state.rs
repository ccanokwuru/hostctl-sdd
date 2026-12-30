//! Shared Web UI application state, activity tracking, and idle watchdog.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use crate::core::config::{load_host_config, HostConfig};
use crate::core::errors::Result;
use crate::mail::MailRuntime;
use crate::routing::{CaddyCli, RealCaddyCli};
use crate::runtime::{ContainerRuntimeCli, SystemdUserCli};
use crate::security::session::load_or_create_session_key;
use crate::security::LoginRateLimiter;

/// Shared state for all Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<Inner>,
}

pub struct Inner {
    pub root: PathBuf,
    pub session_key: [u8; 32],
    pub session_ttl_secs: u32,
    pub secure_cookie_default: bool,
    pub last_activity_ms: AtomicU64,
    pub active_sse_streams: AtomicUsize,
    pub active_mutations: AtomicUsize,
    pub rate_limiter: LoginRateLimiter,
    shutdown_tx: watch::Sender<bool>,
    /// Optional injected service runtime/systemd adapters (used by tests to
    /// exercise service deploys without a real OCI runtime or systemd).
    pub service_runtime_override: Option<Box<dyn ContainerRuntimeCli>>,
    pub service_systemd_override: Option<Box<dyn SystemdUserCli>>,
    pub systemd_user_dir_override: Option<PathBuf>,
    /// Optional injected mail runtime (used by tests / local harnesses).
    pub mail_runtime_override: Option<Box<dyn MailRuntime>>,
    /// Optional injected Caddy CLI adapter (used by tests / local harnesses).
    pub caddy_cli_override: Option<Arc<dyn CaddyCli>>,
}

/// Current Unix time in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl AppState {
    /// Build state, loading/creating the persisted session key.
    pub fn new(root: PathBuf, config: &HostConfig) -> Result<Self> {
        let session_key = load_or_create_session_key(&root)?;
        let (shutdown_tx, _rx) = watch::channel(false);
        Ok(Self {
            inner: Arc::new(Inner {
                root,
                session_key,
                session_ttl_secs: config.ui.session_ttl_secs,
                secure_cookie_default: config.ui.public_exposure.enabled,
                last_activity_ms: AtomicU64::new(now_ms()),
                active_sse_streams: AtomicUsize::new(0),
                active_mutations: AtomicUsize::new(0),
                rate_limiter: LoginRateLimiter::new(),
                shutdown_tx,
                service_runtime_override: None,
                service_systemd_override: None,
                systemd_user_dir_override: None,
                mail_runtime_override: None,
                caddy_cli_override: None,
            }),
        })
    }

    /// Inject mock/in-memory service runtime + systemd adapters. Intended for
    /// tests and local harnesses; production uses the configured OCI runtime
    /// and `systemctl --user`.
    pub fn with_service_cli(
        mut self,
        runtime: Box<dyn ContainerRuntimeCli>,
        systemd: Box<dyn SystemdUserCli>,
        systemd_user_dir: PathBuf,
    ) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.service_runtime_override = Some(runtime);
            inner.service_systemd_override = Some(systemd);
            inner.systemd_user_dir_override = Some(systemd_user_dir);
        }
        self
    }

    /// Inject a mock mail runtime. Intended for tests/local harnesses.
    pub fn with_mail_runtime(mut self, runtime: Box<dyn MailRuntime>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.mail_runtime_override = Some(runtime);
        }
        self
    }

    /// Inject a mock Caddy CLI adapter. Intended for tests/local harnesses.
    pub fn with_caddy_cli(mut self, caddy: Arc<dyn CaddyCli>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.caddy_cli_override = Some(caddy);
        }
        self
    }

    /// Override the systemd user unit target directory (tests).
    pub fn with_systemd_user_dir(mut self, dir: PathBuf) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.systemd_user_dir_override = Some(dir);
        }
        self
    }

    /// Resolve the Caddy CLI adapter for route validation/reload.
    pub fn caddy_cli(&self) -> Result<Arc<dyn CaddyCli>> {
        if let Some(caddy) = &self.inner.caddy_cli_override {
            return Ok(caddy.clone());
        }
        let config = self.load_config()?;
        Ok(Arc::new(RealCaddyCli::new(&config.runtime.resolve())))
    }

    pub fn root(&self) -> &std::path::Path {
        &self.inner.root
    }

    /// Reload `@config/host.json` from disk.
    pub fn load_config(&self) -> Result<HostConfig> {
        load_host_config(&self.inner.root)
    }

    /// Mark recent activity (resets the idle timer).
    pub fn touch(&self) {
        self.inner
            .last_activity_ms
            .store(now_ms(), Ordering::SeqCst);
    }

    pub fn last_activity_ms(&self) -> u64 {
        self.inner.last_activity_ms.load(Ordering::SeqCst)
    }

    pub fn active_sse_streams(&self) -> usize {
        self.inner.active_sse_streams.load(Ordering::SeqCst)
    }

    pub fn active_mutations(&self) -> usize {
        self.inner.active_mutations.load(Ordering::SeqCst)
    }

    /// True when the server should shut down for inactivity (SPEC-08.R2).
    pub fn is_idle(&self, now: u64, idle_timeout_secs: u64) -> bool {
        if idle_timeout_secs == 0 {
            return false;
        }
        let elapsed = now.saturating_sub(self.last_activity_ms());
        elapsed >= idle_timeout_secs.saturating_mul(1000)
            && self.active_sse_streams() == 0
            && self.active_mutations() == 0
    }

    /// Subscribe to the graceful-shutdown signal.
    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.inner.shutdown_tx.subscribe()
    }

    /// Trigger graceful shutdown once.
    pub fn trigger_shutdown(&self) {
        let _ = self.inner.shutdown_tx.send(true);
    }

    /// Begin an SSE stream: increments the active SSE counter and touches activity.
    pub fn begin_sse(&self) -> ActivityGuard {
        self.inner
            .active_sse_streams
            .fetch_add(1, Ordering::SeqCst);
        self.touch();
        ActivityGuard {
            state: self.clone(),
            kind: GuardKind::Sse,
        }
    }

    /// Begin a mutation: increments the active mutation counter and touches activity.
    pub fn begin_mutation(&self) -> ActivityGuard {
        self.inner
            .active_mutations
            .fetch_add(1, Ordering::SeqCst);
        self.touch();
        ActivityGuard {
            state: self.clone(),
            kind: GuardKind::Mutation,
        }
    }
}

#[derive(Clone, Copy)]
enum GuardKind {
    Sse,
    Mutation,
}

/// RAII activity guard; decrements the relevant counter on drop.
pub struct ActivityGuard {
    state: AppState,
    kind: GuardKind,
}

impl ActivityGuard {
    pub fn touch(&self) {
        self.state.touch();
    }
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        match self.kind {
            GuardKind::Sse => {
                self.state
                    .inner
                    .active_sse_streams
                    .fetch_sub(1, Ordering::SeqCst);
            }
            GuardKind::Mutation => {
                self.state
                    .inner
                    .active_mutations
                    .fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.state.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_state() -> (TempDir, AppState) {
        let temp = TempDir::new().unwrap();
        let config = HostConfig::default();
        let state = AppState::new(temp.path().to_path_buf(), &config).unwrap();
        (temp, state)
    }

    #[test]
    fn idle_state_requires_no_sse_or_mutations() {
        let (_temp, state) = test_state();
        let now = state.last_activity_ms();
        assert!(state.is_idle(now + 601_000, 600));
        assert!(!state.is_idle(now + 599_000, 600));
        assert!(!state.is_idle(now + 601_000, 0));

        let sse = state.begin_sse();
        assert_eq!(state.active_sse_streams(), 1);
        assert!(!state.is_idle(now + 601_000, 600));
        drop(sse);
        assert_eq!(state.active_sse_streams(), 0);

        let mutation = state.begin_mutation();
        assert!(!state.is_idle(now + 601_000, 600));
        drop(mutation);
        assert!(state.is_idle(now_ms() + 601_000, 600));
    }
}
