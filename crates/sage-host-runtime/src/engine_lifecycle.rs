//! Deferred startup maintenance (`#1435`), periodic idle/pressure reaping (`#1437`, `#1438`),
//! and bounded host shutdown (`#1443`).

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use sage_workbench_store::checkpoint_and_close_workbench_within;
use tokio::task::AbortHandle;

use crate::dispatch_trace::HostShutdownReport;
use crate::local_engine::{EngineInner, LocalHostEngine};
use crate::local_engine_helpers::DATABASE_CLOSE_LIMIT;

pub(crate) fn spawn_idle_maintenance_loop(
    inner: &Arc<EngineInner>,
    tokio_handle: &tokio::runtime::Handle,
) -> AbortHandle {
    let idle_weak = Arc::downgrade(inner);
    tokio_handle
        .spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(15));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut load_meter = sage_resource_monitor::LoadMeter::default();
            let mut prev_low_mem = false;
            let mut low_mem = false;
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(rt) = idle_weak.upgrade() else {
                    break;
                };
                let reading_low_mem = load_meter.read().load().is_low_on_memory;
                if std::mem::replace(&mut prev_low_mem, reading_low_mem) == reading_low_mem {
                    low_mem = reading_low_mem;
                }
                rt.under_memory_pressure.store(low_mem, Ordering::Release);
                let now = Instant::now();
                rt.acp.release_idle_runtimes_with_pressure(now, low_mem);
                let _ = rt.acp.reap_exited_terminals();
                rt.editor_transfers.prune_expired();
                rt.staged_uploads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .expire_stale(now);
                sage_workspace::path_index::evict_if_idle_with_pressure(now, low_mem);
                if low_mem {
                    sage_git::evict_status_cache_under_pressure();
                    rt.editor_open_cache.clear();
                    rt.kept_reads.clear_all();
                }
            }
        })
        .abort_handle()
}

impl LocalHostEngine {
    /// Runs optional launch maintenance off the critical `open_in` path (`#1435`).
    /// Idempotent across repeated calls.
    pub fn run_deferred_startup_maintenance(&self) {
        if self
            .inner
            .deferred_maintenance_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let _ = sage_workbench_store::purge_side_chats(self.database());
        sage_workbench_store::cleanup_empty_private_chats(self.database());
        if sage_acp_core::CODEX_ASK_NATIVE_APPROVAL_PROVEN {
            let kept = self
                .settings()
                .keep_saved_codex_chats_read_only(self.database(), sage_core::time::now_millis());
            sage_acp_core::hold_back_codex_asking(kept.is_err());
            if let Err(error) = kept {
                tracing::warn!(?error, "saved Codex chats were not set to Read-only");
            }
        }
        sage_acp_service::use_pi_bridge_profile_copy(
            sage_acp_service::pi_bridge_checkout_root(),
            self.profile_dir().join("pi-bridge"),
        );
        self.forget_old_unsaved_text();
        if let Err(error) =
            sage_workbench_store::reconcile_purged_sidecars(self.database(), Some(self.settings()))
        {
            tracing::warn!(%error, "deferred sidecar purge reconciliation failed");
        }
        self.inner
            .deferred_maintenance_completed
            .store(true, Ordering::Release);
    }

    /// Schedules [`Self::run_deferred_startup_maintenance`] on a background blocking task.
    pub fn spawn_deferred_startup_maintenance(&self) {
        if self
            .inner
            .deferred_maintenance_started
            .load(Ordering::Acquire)
        {
            return;
        }
        let engine = self.clone();
        self.tokio_handle().spawn_blocking(move || {
            engine.run_deferred_startup_maintenance();
        });
    }

    pub fn is_under_memory_pressure(&self) -> bool {
        self.inner.under_memory_pressure.load(Ordering::Acquire)
    }

    pub fn shutdown_blocking(&self) {
        let budget = sage_acp_core::close_budget().saturating_add(DATABASE_CLOSE_LIMIT);
        let _ = self.shutdown_blocking_within(budget);
    }

    /// Deterministically drains host subsystems, ACP runtimes, attached terminals, and
    /// pooled SQLite WAL checkpoints within `budget` (`#1443`).
    pub fn shutdown_blocking_within(&self, budget: Duration) -> HostShutdownReport {
        let started = Instant::now();
        self.inner.is_quitting.store(true, Ordering::Release);
        if let Some(abort) = self
            .inner
            .idle_release_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            abort.abort();
        }
        self.cancel_clones();
        self.inner.logins.end_all();
        self.inner.import_jobs.cancel_all();
        self.inner.harness_installs.cancel_all();
        self.inner.remote_browser.clear_all();
        self.inner.editor_transfers.clear_all();
        self.inner.editor_open_cache.clear();
        self.inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_all();
        self.inner.kept_reads.clear_all();
        self.inner.terminal_streams.clear_all();
        let _ = self.inner.terminals.shutdown();

        let acp_budget = budget
            .saturating_sub(DATABASE_CLOSE_LIMIT.min(budget / 3))
            .max(Duration::from_millis(100));
        let acp = match self.inner.acp.shutdown_blocking_within(acp_budget) {
            Ok(report) => Some(report),
            Err(error) => {
                tracing::warn!(?error, "ACP service shutdown reported an error");
                None
            }
        };

        let db_budget = budget
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(250));
        let database = self.inner.database.clone();
        let settings = self.inner.settings.clone();
        let closing = self.inner.tokio.spawn_blocking(move || {
            checkpoint_and_close_workbench_within(&database, &settings, db_budget)
        });
        let closed = self.inner.tokio.block_on(async {
            tokio::time::timeout(
                db_budget.saturating_add(Duration::from_millis(250)),
                closing,
            )
            .await
        });
        let mut timed_out = false;
        let workbench = match closed {
            Ok(Ok(Ok(report))) => Some(report),
            Ok(Ok(Err(error))) => {
                tracing::warn!(%error, "could not close the workbench databases cleanly");
                None
            }
            Err(_) => {
                timed_out = true;
                tracing::warn!("the database was still busy, the next start cleans it up");
                None
            }
            Ok(Err(_)) => None,
        };
        HostShutdownReport {
            acp,
            workbench,
            timed_out,
        }
    }
}
