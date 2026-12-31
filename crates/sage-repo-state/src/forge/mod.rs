//! The contained `gh` forge adapter: process containment, the per-host
//! availability probe, the batched GraphQL pull-request query, failure
//! classification and URL/remote parsing. Per-host status is cached here so
//! a missing, signed-out or rate-limited `gh` is not asked again until it
//! might have changed.

mod classify;
mod gh_process;
pub(crate) mod graphql;
mod probe;
mod url;

use sage_core::sync::lock;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

pub use classify::{ForgeError, ForgeStatus, MAX_ERROR_BYTES};
pub use gh_process::GhConfig;
pub use sage_git::gh_program::{macos_gh_fallback_dirs, resolve_gh_program_with_fallbacks};
pub use url::{
    GITHUB_HOST, PrKey, RemoteIdentity, is_known_non_github_host, is_valid_host, is_valid_slug,
    parse_pr_url, parse_remote_url,
};

/// How long a probe result stands before `gh` is asked again.
const PROBE_TTL: Duration = Duration::from_secs(10 * 60);
/// Minimum cooldown across window Alt-Tabs before re-probing missing/signed-out `gh`.
const UNREADY_FOCUS_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_HOSTS: usize = 16;

/// Bounded per-host forge status with probe expiry.
#[derive(Default)]
pub(crate) struct ForgeHosts {
    hosts: Mutex<HashMap<String, (ForgeStatus, Instant)>>,
}

impl ForgeHosts {
    pub(crate) fn status(&self, host: &str) -> ForgeStatus {
        if is_known_non_github_host(host) {
            return ForgeStatus::NonGitHubRemote;
        }
        self.lock()
            .get(host)
            .map(|(status, _)| *status)
            .unwrap_or_default()
    }

    /// The cached status while it stands; `None` when a probe is due.
    pub(crate) fn fresh_status(&self, host: &str, now_ms: i64) -> Option<ForgeStatus> {
        if is_known_non_github_host(host) {
            return Some(ForgeStatus::NonGitHubRemote);
        }
        let hosts = self.lock();
        let (status, at) = hosts.get(host)?;
        match status {
            ForgeStatus::RateLimited { reset_at_ms } if *reset_at_ms <= now_ms => None,
            ForgeStatus::RateLimited { .. } => Some(*status),
            ForgeStatus::Unknown => None,
            _ if at.elapsed() >= PROBE_TTL => None,
            _ => Some(*status),
        }
    }

    pub(crate) fn set(&self, host: &str, status: ForgeStatus) {
        let mut hosts = self.lock();
        if hosts.len() >= MAX_HOSTS && !hosts.contains_key(host) {
            let oldest = hosts
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(h, _)| h.clone());
            if let Some(oldest) = oldest {
                hosts.remove(&oldest);
            }
        }
        hosts.insert(host.to_owned(), (status, Instant::now()));
    }

    /// Clears cached probe/auth/rate-limit state for `host` after an account switch.
    pub(crate) fn clear_host(&self, host: &str) {
        self.lock().remove(host);
    }

    /// Forgets results that may have changed so the next need probes again
    /// (window focus), keeping a 60s cooldown on `GhMissing` / `NotAuthenticated`
    /// across Alt-Tabs and holding rate limits until their reset.
    pub(crate) fn expire_unready_on_focus(&self, now_ms: i64) {
        self.lock().retain(|_, (status, at)| match status {
            ForgeStatus::Ready | ForgeStatus::NonGitHubRemote => true,
            ForgeStatus::RateLimited { reset_at_ms } => *reset_at_ms > now_ms,
            ForgeStatus::GhMissing | ForgeStatus::NotAuthenticated => {
                at.elapsed() < UNREADY_FOCUS_COOLDOWN
            }
            ForgeStatus::Offline | ForgeStatus::Unknown => false,
        });
    }

    /// Forgets unready results immediately (explicit user refresh / push).
    /// A rate limit still stands until its reset.
    pub(crate) fn expire_unready(&self, now_ms: i64) {
        self.lock().retain(|_, (status, _)| match status {
            ForgeStatus::Ready | ForgeStatus::NonGitHubRemote => true,
            ForgeStatus::RateLimited { reset_at_ms } => *reset_at_ms > now_ms,
            _ => false,
        });
    }

    /// Probes `host` unless a fresh status stands.
    pub(crate) async fn ensure(&self, config: &GhConfig, host: &str, now_ms: i64) -> ForgeStatus {
        if let Some(status) = self.fresh_status(host, now_ms) {
            return status;
        }
        let status = probe::probe_host(config, host, now_ms).await;
        self.set(host, status);
        status
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (ForgeStatus, Instant)>> {
        lock(&self.hosts)
    }
}
