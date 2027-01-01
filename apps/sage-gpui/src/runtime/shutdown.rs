//! Coordinated bounded desktop shutdown and settings flush registry (`#1443`, `#1383`).
//!
//! Ensures all coalesced UI writers (layout, editor options, shortcuts) flush their final
//! valid revision BEFORE `LocalHostEngine::shutdown_blocking_within` drains pooled SQLite
//! readers and runs final WAL truncation, all within a single deterministic budget.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sage_workbench_store::SettingsStore;
use tokio::sync::Notify;

use super::{BackendEvent, BackendRuntime, RuntimeEvent, RuntimeInner};

const SHUTDOWN_BUDGET: Duration = Duration::from_secs(2);
const QUIT_FLUSH_WAIT_BUDGET: Duration = Duration::from_secs(2);
#[cfg(windows)]
const DATABASE_CLOSE_LIMIT: Duration = Duration::from_secs(1);

static QUIT_SETTINGS_FLUSHES: Mutex<Vec<fn(&SettingsStore)>> = Mutex::new(Vec::new());
static QUIT_LAYOUT_FLUSHES: Mutex<Vec<fn()>> = Mutex::new(Vec::new());
static ACTIVE_TOAST_RUNTIME: Mutex<Option<Weak<RuntimeInner>>> = Mutex::new(None);
type QuitFlushMap = Mutex<HashMap<usize, Arc<QuitFlushState>>>;
static QUIT_FLUSH_STATES: LazyLock<QuitFlushMap> = LazyLock::new(Mutex::default);

struct QuitFlushState {
    pending: AtomicUsize,
    notify: Notify,
}

/// RAII token held by async quit flush handlers (`WorkbenchView`, `CodeDocument::finish_at_quit`,
/// remote quit drains) so runtime teardown never closes SQLite or remote hosts before they settle (`#1443`).
struct QuitFlushGuard {
    state: Arc<QuitFlushState>,
}

impl Drop for QuitFlushGuard {
    fn drop(&mut self) {
        if self.state.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.state.notify.notify_waiters();
        }
    }
}

#[cfg(windows)]
pub(crate) fn shutdown_limit() -> Duration {
    sage_acp_core::close_budget() * 2 + DATABASE_CLOSE_LIMIT
}

impl BackendRuntime {
    fn quit_flush_key(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    fn quit_flush_state(&self) -> Arc<QuitFlushState> {
        let mut map = lock(&QUIT_FLUSH_STATES);
        Arc::clone(map.entry(self.quit_flush_key()).or_insert_with(|| {
            Arc::new(QuitFlushState {
                pending: AtomicUsize::new(0),
                notify: Notify::new(),
            })
        }))
    }

    /// Registers an active quit-flush task that must settle before runtime teardown (`#1443`).
    pub fn begin_quit_flush(&self) -> impl Drop + Send + Sync + 'static + use<> {
        let state = self.quit_flush_state();
        state.pending.fetch_add(1, Ordering::AcqRel);
        QuitFlushGuard { state }
    }

    /// Returns the number of currently active quit-flush guards for this runtime (`#1443`).
    pub fn active_quit_flushes(&self) -> usize {
        lock(&QUIT_FLUSH_STATES)
            .get(&self.quit_flush_key())
            .map_or(0, |s| s.pending.load(Ordering::Acquire))
    }

    /// Yields and asynchronously awaits all active `QuitFlushGuard` holders up to `QUIT_FLUSH_WAIT_BUDGET`
    /// without blocking GPUI's foreground executor, so peer `on_app_quit` futures run to completion
    /// before SQLite checkpointing and remote host teardown begin (`#1443`).
    pub async fn await_quit_flushes(&self) -> bool {
        self.await_quit_flushes_within(QUIT_FLUSH_WAIT_BUDGET).await
    }

    pub async fn await_quit_flushes_within(&self, budget: Duration) -> bool {
        let state = self.quit_flush_state();
        let tokio = self.tokio_handle();
        tokio
            .spawn(async move {
                tokio::task::yield_now().await;
                let deadline = Instant::now() + budget;
                loop {
                    if state.pending.load(Ordering::Acquire) == 0 {
                        return true;
                    }
                    let notified = state.notify.notified();
                    if state.pending.load(Ordering::Acquire) == 0 {
                        return true;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return state.pending.load(Ordering::Acquire) == 0;
                    }
                    if tokio::time::timeout(remaining, notified).await.is_err() {
                        return state.pending.load(Ordering::Acquire) == 0;
                    }
                }
            })
            .await
            .unwrap_or(false)
    }

    pub(crate) fn register_settings_quit_flush(flush: fn(&SettingsStore)) {
        let mut flushes = lock(&QUIT_SETTINGS_FLUSHES);
        if !flushes.iter().any(|&f| std::ptr::fn_addr_eq(f, flush)) {
            flushes.push(flush);
        }
    }

    pub(crate) fn register_layout_quit_flush(flush: fn()) {
        let mut flushes = lock(&QUIT_LAYOUT_FLUSHES);
        if !flushes.iter().any(|&f| std::ptr::fn_addr_eq(f, flush)) {
            flushes.push(flush);
        }
    }

    pub(crate) fn set_active_toast_runtime(runtime: &Self) {
        *lock(&ACTIVE_TOAST_RUNTIME) = Some(std::sync::Arc::downgrade(&runtime.inner));
    }

    pub(crate) fn emit_active_toast(message: String, is_error: bool) {
        if let Some(inner) = lock(&ACTIVE_TOAST_RUNTIME).as_ref().and_then(Weak::upgrade) {
            let _ = inner
                .runtime_events
                .send(RuntimeEvent::Local(BackendEvent::Toast {
                    message,
                    is_error,
                }));
        }
    }

    /// Flushes all coalesced local durable owners (layout + settings/shortcuts/options)
    /// before closing SQLite databases (`#1443`).
    pub fn flush_durable_writers(&self) {
        let layout_flushes = lock(&QUIT_LAYOUT_FLUSHES).clone();
        for flush in layout_flushes {
            flush();
        }
        let settings_flushes = lock(&QUIT_SETTINGS_FLUSHES).clone();
        let settings = self.settings().clone();
        for flush in settings_flushes {
            flush(&settings);
        }
    }

    pub fn shutdown_background_workers(&self) {
        self.shutdown_background_workers_within(SHUTDOWN_BUDGET);
    }

    pub fn shutdown_background_workers_within(
        &self,
        budget: Duration,
    ) -> sage_host_runtime::HostShutdownReport {
        self.cancel_voice_download();
        self.inner.voice.shutdown_all_workers();
        self.flush_durable_writers();
        self.inner.remote_hosts.shutdown_all();
        self.end_sharing_before_quit();
        let report = self.inner.engine.shutdown_blocking_within(budget);
        lock(&QUIT_FLUSH_STATES).remove(&self.quit_flush_key());
        if sage_core::perf_trace::is_enabled()
            && let Err(error) = sage_core::perf_trace::flush_global_report()
        {
            tracing::warn!(%error, "could not flush perf trace report on shutdown");
        }
        report
    }

    pub fn runtime_owner_memory_stats(&self) -> Vec<sage_resource_monitor::OwnerMemoryStat> {
        use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

        let host_stats = self.inner.engine.host_resource_stats();
        let rh = &self.inner.remote_hosts;
        let repo_count = super::remote_hosts::transport::lock(&rh.repo_snapshots).len();
        let root_count = super::remote_hosts::transport::lock(&rh.root_paths_cache).len();
        let (tunnel_bytes, tunnel_streams, active_proxies) = {
            let sessions = super::remote_hosts::transport::lock(&rh.sessions);
            let (mut bytes, mut streams, mut proxies) = (0u64, 0usize, 0usize);
            for active in sessions.values() {
                let flow = active.session.tunnel_flow_stats();
                bytes = bytes.saturating_add(flow.queued_bytes as u64);
                streams = streams.saturating_add(flow.active_streams);
                if active.socks_proxy.try_lock().is_ok_and(|g| g.is_some()) {
                    proxies = proxies.saturating_add(1);
                }
            }
            (bytes, streams, proxies)
        };
        let open_terms: usize = super::remote_hosts::transport::lock(&rh.open_terminals)
            .values()
            .map(std::collections::HashMap::len)
            .sum();
        vec![
            self.inner.diff_cache.owner_memory_stat(),
            self.inner.lsp.owner_memory_stat(),
            OwnerMemoryStat {
                owner_key: "runtime.kept_reads".to_owned(),
                class: OwnerRetentionClass::IntentionalWarmCache,
                live_bytes: host_stats.kept_reads_bytes as u64,
                live_count: host_stats.kept_reads_entries,
                cap_bytes: None,
                cap_count: None,
                active_jobs: 0,
                active_subscriptions: 0,
            },
            OwnerMemoryStat {
                owner_key: "runtime.remote_terminal_streams".to_owned(),
                class: OwnerRetentionClass::ActiveCommand,
                live_bytes: host_stats.remote_terminal_replay_bytes as u64,
                live_count: host_stats.remote_terminal_streams as usize + open_terms,
                cap_bytes: None,
                cap_count: None,
                active_jobs: 0,
                active_subscriptions: host_stats.remote_terminal_streams as usize,
            },
            OwnerMemoryStat {
                owner_key: "runtime.remote_tunnels".to_owned(),
                class: OwnerRetentionClass::ActiveCommand,
                live_bytes: tunnel_bytes,
                live_count: tunnel_streams + active_proxies,
                cap_bytes: None,
                cap_count: None,
                active_jobs: tunnel_streams,
                active_subscriptions: 0,
            },
            OwnerMemoryStat {
                owner_key: "runtime.remote_hosts_cache".to_owned(),
                class: OwnerRetentionClass::IntentionalWarmCache,
                live_bytes: ((repo_count * 4096) + (root_count * 512)) as u64,
                live_count: repo_count + root_count,
                cap_bytes: None,
                cap_count: None,
                active_jobs: rh.connect_gate.in_flight_count(),
                active_subscriptions: 0,
            },
        ]
    }
}
