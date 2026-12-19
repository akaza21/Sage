use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_db::database::Database;
use sage_workbench_store::{SubthreadState, list_delegated_subthreads};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::runner::{AdmittedHarness, ChildRunner};
use super::wire::{
    DelegationError, DelegationErrorCode, SubthreadView, WaitArgs, WaitResult, summary_to_view,
};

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

pub(super) struct WaitContext<'a> {
    pub database: &'a Database,
    pub waiters: &'a Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    pub stalled: &'a Arc<Mutex<HashSet<String>>>,
    pub shutdown: &'a Arc<Notify>,
    pub runner: Option<Arc<dyn ChildRunner>>,
}

struct WaiterGuard {
    waiters: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    parent_chat_id: String,
    notify: Arc<Notify>,
}

impl WaiterGuard {
    fn acquire(waiters: &Arc<Mutex<HashMap<String, Arc<Notify>>>>, parent_chat_id: &str) -> Self {
        let notify = {
            let mut guard = waiters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .entry(parent_chat_id.to_owned())
                .or_insert_with(|| Arc::new(Notify::new()))
                .clone()
        };
        Self {
            waiters: Arc::clone(waiters),
            parent_chat_id: parent_chat_id.to_owned(),
            notify,
        }
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut guard = self
            .waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.get(&self.parent_chat_id)
            && Arc::ptr_eq(entry, &self.notify)
            && Arc::strong_count(entry) <= 2
        {
            guard.remove(&self.parent_chat_id);
        }
    }
}

/// Zero-polling, cancellation-safe wait (Hardening H4 + F5 active-set snapshot).
pub(super) async fn wait_for_subthreads(
    ctx: WaitContext<'_>,
    project_id: &str,
    parent_chat_id: &str,
    args: &WaitArgs,
    disconnect: Arc<WaitCancelToken>,
) -> Result<WaitResult, DelegationError> {
    let wait_all = match args.wait_for.as_deref().unwrap_or("any") {
        "any" => false,
        "all" => true,
        other => {
            return Err(DelegationError::invalid_arguments(format!(
                "Invalid waitFor '{other}'"
            )));
        }
    };
    let settled_only = match args.until.as_deref().unwrap_or("attention") {
        "attention" => false,
        "settled" => true,
        other => {
            return Err(DelegationError::invalid_arguments(format!(
                "Invalid until '{other}'"
            )));
        }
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
            let active = sage_core::blocking::in_place(|| {
                list_delegated_subthreads(ctx.database, project_id, Some(parent_chat_id), true)
            })
            .map_err(|_| {
                DelegationError::new(DelegationErrorCode::Internal, "Failed to read sub-agents")
            })?;
            if active.is_empty() {
                return Ok(WaitResult {
                    timed_out: false,
                    subthreads: Vec::new(),
                });
            }
            active.into_iter().map(|s| s.child_chat_id).collect()
        }
    };

    let guard = WaiterGuard::acquire(ctx.waiters, parent_chat_id);
    loop {
        let notified = guard.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let views = load_wait_targets(&ctx, project_id, parent_chat_id, &target_ids)?;
        if disconnect.is_cancelled() {
            return Ok(WaitResult {
                timed_out: true,
                subthreads: views,
            });
        }
        if views.is_empty() || matches_wait_condition(&views, wait_all, settled_only) {
            return Ok(WaitResult {
                timed_out: false,
                subthreads: views,
            });
        }

        let sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(sleep);
        tokio::select! {
            _ = &mut notified => continue,
            _ = &mut sleep => {
                let final_views = load_wait_targets(&ctx, project_id, parent_chat_id, &target_ids)?;
                let met = matches_wait_condition(&final_views, wait_all, settled_only);
                return Ok(WaitResult { timed_out: !met, subthreads: final_views });
            }
            _ = disconnect.cancelled() => {
                let final_views = load_wait_targets(&ctx, project_id, parent_chat_id, &target_ids)?;
                return Ok(WaitResult { timed_out: true, subthreads: final_views });
            }
            _ = ctx.shutdown.notified() => {
                let final_views = load_wait_targets(&ctx, project_id, parent_chat_id, &target_ids)?;
                return Ok(WaitResult { timed_out: true, subthreads: final_views });
            }
        }
    }
}

fn load_wait_targets(
    ctx: &WaitContext<'_>,
    project_id: &str,
    parent_chat_id: &str,
    target_ids: &[String],
) -> Result<Vec<SubthreadView>, DelegationError> {
    let all = sage_core::blocking::in_place(|| {
        list_delegated_subthreads(ctx.database, project_id, Some(parent_chat_id), false)
    })
    .map_err(|_| {
        DelegationError::new(DelegationErrorCode::Internal, "Failed to read sub-agents")
    })?;
    let harnesses = ctx
        .runner
        .as_ref()
        .map(|r| r.admitted_harnesses())
        .unwrap_or_default();
    let stalled_set = ctx
        .stalled
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut out = Vec::with_capacity(target_ids.len());
    for id in target_ids {
        let found = all
            .iter()
            .find(|s| &s.child_chat_id == id)
            .cloned()
            .ok_or_else(|| {
                DelegationError::new(DelegationErrorCode::NotFound, "Sub-agent not found")
            })?;
        let stalled = stalled_set.contains(&found.child_chat_id);
        let (brand, model_name) = resolve_display(&found.binding_id, &found.model_id, &harnesses);
        out.push(summary_to_view(found, brand, model_name, stalled));
    }
    Ok(out)
}

fn matches_wait_condition(views: &[SubthreadView], wait_all: bool, settled_only: bool) -> bool {
    let check = |v: &SubthreadView| {
        if settled_only {
            v.state.is_settled()
        } else {
            v.state.is_settled() || v.state == SubthreadState::Waiting
        }
    };
    if wait_all {
        views.iter().all(check)
    } else {
        views.iter().any(check)
    }
}

pub(crate) fn resolve_display(
    binding_id: &Option<String>,
    model_id: &Option<String>,
    harnesses: &[AdmittedHarness],
) -> (Option<sage_domain::harness::HarnessBrand>, Option<String>) {
    let harness = binding_id
        .as_deref()
        .and_then(|id| harnesses.iter().find(|h| h.harness_id == id));
    let brand = harness.and_then(|h| h.brand);
    let model_name = model_id.as_deref().and_then(|mid| {
        harness.and_then(|h| {
            h.models
                .iter()
                .find(|m| m.model_id == mid)
                .map(|m| m.display_name.clone())
        })
    });
    (brand, model_name)
}
