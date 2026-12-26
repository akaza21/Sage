use std::time::Duration;

use sage_core::blocking::in_place;
use sage_workbench_store::{DelegatedSubthreadSummary, SubthreadState, list_delegated_subthreads};
use tokio::sync::watch;
use tokio::time::Instant;

use super::runner::{AdmittedHarness, find_harness};
use super::supervisor_handle::DelegationHandle;
use super::wire::{DelegationError, SubthreadView, WaitArgs, WaitResult, choice, summary_to_view};

pub(super) const MAX_WAIT_SECS: u64 = 30;
const DEFAULT_WAIT_SECS: u64 = 20;

/// Latched cancellation token for H4/N2 wait interruption so signals arriving
/// before `select!` arms are never lost.
#[derive(Default)]
pub struct WaitCancelToken(watch::Sender<bool>);

impl WaitCancelToken {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub(super) fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    async fn cancelled(&self) {
        let _ = self.0.subscribe().wait_for(|cancelled| *cancelled).await;
    }
}

impl DelegationHandle {
    /// Zero-polling, cancellation-safe wait (Hardening H4 + F5 active-set snapshot).
    pub async fn wait_for(
        &self,
        project: &str,
        parent: &str,
        args: &WaitArgs,
        disconnect: &WaitCancelToken,
    ) -> Result<WaitResult, DelegationError> {
        let wait_all = choice("waitFor", args.wait_for.as_deref(), |raw| match raw {
            "any" => Some(false),
            "all" => Some(true),
            _ => None,
        })?
        .unwrap_or(false);
        let settled_only = choice("until", args.until.as_deref(), |raw| match raw {
            "attention" => Some(false),
            "settled" => Some(true),
            _ => None,
        })?
        .unwrap_or(false);
        let timeout = args.timeout_secs.unwrap_or(DEFAULT_WAIT_SECS);
        let deadline = Instant::now() + Duration::from_secs(timeout.clamp(1, MAX_WAIT_SECS));

        // F5: default wait snapshots the currently non-settled children once so
        // already-settled siblings never trigger immediate busy-loop returns.
        let targets = match &args.subthread_ids {
            Some(ids) => ids.clone(),
            None => {
                let active = self.children(project, parent, true)?;
                active.into_iter().map(|s| s.child_chat_id).collect()
            }
        };
        let ends_wait = |view: &SubthreadView| {
            view.state.is_settled() || !settled_only && view.state == SubthreadState::Waiting
        };
        let mut changed = self.shared.changed.subscribe();
        let mut expired = false;
        loop {
            let stopped = *changed.borrow_and_update() || disconnect.is_cancelled();
            let subthreads = self.wait_targets(project, parent, &targets)?;
            let met = subthreads.is_empty()
                || if wait_all {
                    subthreads.iter().all(ends_wait)
                } else {
                    subthreads.iter().any(ends_wait)
                };
            if stopped || expired || met {
                return Ok(WaitResult {
                    timed_out: !subthreads.is_empty() && (stopped || !met),
                    subthreads,
                });
            }
            tokio::select! {
                _ = changed.changed() => {}
                () = tokio::time::sleep_until(deadline) => expired = true,
                () = disconnect.cancelled() => {}
            }
        }
    }

    pub(super) fn children(
        &self,
        project: &str,
        parent: &str,
        active_only: bool,
    ) -> Result<Vec<DelegatedSubthreadSummary>, DelegationError> {
        in_place(|| list_delegated_subthreads(&self.database, project, Some(parent), active_only))
            .map_err(|_| DelegationError::internal("Failed to read sub-agents"))
    }

    fn wait_targets(
        &self,
        project: &str,
        parent: &str,
        targets: &[String],
    ) -> Result<Vec<SubthreadView>, DelegationError> {
        let all = self.children(project, parent, false)?;
        let harnesses = self.harnesses();
        targets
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
