use sage_core::sync::lock;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_workbench_store::{DelegatedSubthreadSummary, SubthreadState, list_delegated_subthreads};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::runner::{AdmittedHarness, find_harness};
use super::supervisor_handle::DelegationHandle;
use super::wire::{DelegationError, SubthreadView, WaitArgs, WaitResult, summary_to_view};

const MAX_WAIT_SECS: u64 = 30;
const DEFAULT_WAIT_SECS: u64 = 20;

/// Latched cancellation token for H4/N2 wait interruption so signals arriving
/// before `select!` arms are never lost.
#[derive(Default)]
pub struct WaitCancelToken {
    cancelled: AtomicBool,
    notify: Notify,
}

impl WaitCancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

type Waiters = Arc<Mutex<HashMap<String, Arc<Notify>>>>;

struct WaiterGuard {
    waiters: Waiters,
    parent_chat_id: String,
    notify: Arc<Notify>,
}

impl WaiterGuard {
    fn acquire(waiters: &Waiters, parent_chat_id: &str) -> Self {
        let notify = lock(waiters)
            .entry(parent_chat_id.to_owned())
            .or_default()
            .clone();
        Self {
            waiters: Arc::clone(waiters),
            parent_chat_id: parent_chat_id.to_owned(),
            notify,
        }
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut guard = lock(&self.waiters);
        if let Some(entry) = guard.get(&self.parent_chat_id)
            && Arc::ptr_eq(entry, &self.notify)
            && Arc::strong_count(entry) <= 2
        {
            guard.remove(&self.parent_chat_id);
        }
    }
}

impl DelegationHandle {
    /// Zero-polling, cancellation-safe wait (Hardening H4 + F5 active-set snapshot).
    pub async fn wait_for(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        args: &WaitArgs,
        disconnect: Arc<WaitCancelToken>,
    ) -> Result<WaitResult, DelegationError> {
        let wait_all = match args.wait_for.as_deref().unwrap_or("any") {
            "any" => false,
            "all" => true,
            other => return Err(DelegationError::unknown("waitFor", other)),
        };
        let settled_only = match args.until.as_deref().unwrap_or("attention") {
            "attention" => false,
            "settled" => true,
            other => return Err(DelegationError::unknown("until", other)),
        };
        let timeout_secs = args
            .timeout_secs
            .unwrap_or(DEFAULT_WAIT_SECS)
            .clamp(1, MAX_WAIT_SECS);
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);

        // F5: default wait snapshots the currently non-settled children once so
        // already-settled siblings never trigger immediate busy-loop returns.
        let target_ids: Vec<String> = match &args.subthread_ids {
            Some(ids) => ids.clone(),
            None => {
                let active = self.children(project_id, parent_chat_id, true)?;
                active.into_iter().map(|s| s.child_chat_id).collect()
            }
        };
        if args.subthread_ids.is_none() && target_ids.is_empty() {
            return Ok(WaitResult {
                timed_out: false,
                subthreads: Vec::new(),
            });
        }
        let load = || self.wait_targets(project_id, parent_chat_id, &target_ids);
        let is_met = |views: &[SubthreadView]| {
            let mut met = views.iter().map(|view| {
                view.state.is_settled() || !settled_only && view.state == SubthreadState::Waiting
            });
            if wait_all {
                met.all(|met| met)
            } else {
                met.any(|met| met)
            }
        };

        let guard = WaiterGuard::acquire(&self.waiters, parent_chat_id);
        loop {
            let notified = guard.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let subthreads = load()?;
            let cancelled = disconnect.is_cancelled();
            if cancelled || subthreads.is_empty() || is_met(&subthreads) {
                return Ok(WaitResult {
                    timed_out: cancelled,
                    subthreads,
                });
            }
            let expired = tokio::select! {
                () = &mut notified => continue,
                () = tokio::time::sleep_until(deadline) => true,
                () = disconnect.cancelled() => false,
                () = self.shutdown.notified() => false,
            };
            let subthreads = load()?;
            return Ok(WaitResult {
                timed_out: !(expired && is_met(&subthreads)),
                subthreads,
            });
        }
    }

    fn children(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        active_only: bool,
    ) -> Result<Vec<DelegatedSubthreadSummary>, DelegationError> {
        sage_core::blocking::in_place(|| {
            list_delegated_subthreads(
                &self.database,
                project_id,
                Some(parent_chat_id),
                active_only,
            )
        })
        .map_err(|_| DelegationError::internal("Failed to read sub-agents"))
    }

    fn wait_targets(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        target_ids: &[String],
    ) -> Result<Vec<SubthreadView>, DelegationError> {
        let all = self.children(project_id, parent_chat_id, false)?;
        let harnesses = self.harnesses();
        target_ids
            .iter()
            .map(|id| {
                all.iter()
                    .find(|child| child.child_chat_id == *id)
                    .map(|child| self.view(child.clone(), &harnesses))
                    .ok_or_else(DelegationError::not_found)
            })
            .collect()
    }

    pub(super) fn harnesses(&self) -> Vec<AdmittedHarness> {
        self.runner()
            .map(|runner| runner.admitted_harnesses())
            .unwrap_or_default()
    }

    pub(super) fn view(
        &self,
        child: DelegatedSubthreadSummary,
        harnesses: &[AdmittedHarness],
    ) -> SubthreadView {
        let harness = find_harness(harnesses, child.binding_id.as_deref());
        let model = harness.and_then(|harness| harness.model(child.model_id.as_deref()));
        let stalled = self.is_stalled(&child.child_chat_id);
        summary_to_view(
            child,
            harness.and_then(|harness| harness.brand),
            model.map(|model| model.display_name.clone()),
            stalled,
        )
    }
}
