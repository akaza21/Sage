use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::database::Database;
use sage_workbench_store::{ReconcileReport, SubthreadState, list_delegated_subthreads};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::Instant;

use super::runner::{AdmittedHarness, ChildRunner, DelegationNoticeSink, DispatchReceipt};
use super::wire::{
    DelegationError, DelegationErrorCode, SubthreadView, WaitArgs, WaitResult, summary_to_view,
};

pub(super) const SUPERVISOR_CHANNEL_CAPACITY: usize = 256;
const MAX_WAIT_SECS: u64 = 30;
const DEFAULT_WAIT_SECS: u64 = 20;

#[derive(Debug)]
pub(super) enum SupervisorCmd {
    TurnNotice {
        project_id: String,
        chat_id: String,
    },
    DispatchQueued {
        project_id: String,
        child_chat_id: String,
        prompt: String,
        access_mode: SessionAccessMode,
    },
    SendMessage {
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        prompt: String,
        delivery: String,
        reply: oneshot::Sender<Result<DispatchReceipt, DelegationError>>,
    },
    CancelSubthread {
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        cascade: bool,
        reason: String,
        notify_parent: bool,
        reply: oneshot::Sender<Result<(bool, Vec<String>), DelegationError>>,
    },
    CancelDescendants {
        project_id: String,
        parent_chat_id: String,
        reason: String,
        reply: oneshot::Sender<Vec<String>>,
    },
    Reconcile {
        missing_bindings: HashSet<String>,
        reply: oneshot::Sender<ReconcileReport>,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct DelegationHandle {
    pub(super) tx: mpsc::Sender<SupervisorCmd>,
    pub(super) database: Database,
    pub(super) resync: Arc<AtomicBool>,
    pub(super) shutdown: Arc<Notify>,
    pub(super) waiters: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    pub(super) stalled: Arc<Mutex<HashSet<String>>>,
    pub(super) runner: Arc<Mutex<Option<Arc<dyn ChildRunner>>>>,
    pub(super) notice_sink: Arc<Mutex<Option<DelegationNoticeSink>>>,
}

impl DelegationHandle {
    pub fn set_runner(&self, runner: Arc<dyn ChildRunner>) {
        *self
            .runner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(runner);
    }

    pub fn set_notice_sink(&self, sink: DelegationNoticeSink) {
        *self
            .notice_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
    }

    pub fn runner(&self) -> Option<Arc<dyn ChildRunner>> {
        self.runner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn is_stalled(&self, child_chat_id: &str) -> bool {
        self.stalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(child_chat_id)
    }

    pub fn notify_turn_notice(&self, project_id: String, chat_id: String) {
        if self
            .tx
            .try_send(SupervisorCmd::TurnNotice {
                project_id,
                chat_id,
            })
            .is_err()
        {
            self.resync.store(true, Ordering::Release);
        }
    }

    pub fn dispatch_queued(
        &self,
        project_id: String,
        child_chat_id: String,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        let _ = self.tx.try_send(SupervisorCmd::DispatchQueued {
            project_id,
            child_chat_id,
            prompt,
            access_mode,
        });
    }

    pub async fn send_message(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        prompt: String,
        delivery: String,
    ) -> Result<DispatchReceipt, DelegationError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(SupervisorCmd::SendMessage {
                project_id,
                parent_chat_id,
                child_chat_id,
                prompt,
                delivery,
                reply: tx,
            })
            .await
            .map_err(|_| {
                DelegationError::new(
                    DelegationErrorCode::Internal,
                    "Delegation supervisor unavailable",
                )
            })?;
        rx.await.map_err(|_| {
            DelegationError::new(
                DelegationErrorCode::Internal,
                "Delegation supervisor dropped reply",
            )
        })?
    }

    pub async fn cancel_subthread(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        cascade: bool,
        reason: String,
        notify_parent: bool,
    ) -> Result<(bool, Vec<String>), DelegationError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(SupervisorCmd::CancelSubthread {
                project_id,
                parent_chat_id,
                child_chat_id,
                cascade,
                reason,
                notify_parent,
                reply: tx,
            })
            .await
            .map_err(|_| {
                DelegationError::new(
                    DelegationErrorCode::Internal,
                    "Delegation supervisor unavailable",
                )
            })?;
        rx.await.map_err(|_| {
            DelegationError::new(
                DelegationErrorCode::Internal,
                "Delegation supervisor dropped reply",
            )
        })?
    }

    pub async fn cancel_descendants(
        &self,
        project_id: String,
        parent_chat_id: String,
        reason: String,
    ) -> Vec<String> {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(SupervisorCmd::CancelDescendants {
                project_id,
                parent_chat_id,
                reason,
                reply: tx,
            })
            .await
            .is_err()
        {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    pub async fn reconcile_on_startup(
        &self,
        missing_bindings: HashSet<String>,
    ) -> Option<ReconcileReport> {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(SupervisorCmd::Reconcile {
                missing_bindings,
                reply: tx,
            })
            .await
            .is_err()
        {
            return None;
        }
        rx.await.ok()
    }

    /// Zero-polling, cancellation-safe wait (Hardening H4).
    pub async fn wait_for(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        args: &WaitArgs,
        disconnect: Arc<Notify>,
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
        let notify = self.waiter_for(parent_chat_id);

        loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let views = self.load_wait_targets(project_id, parent_chat_id, &args.subthread_ids)?;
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
                    let final_views = self.load_wait_targets(project_id, parent_chat_id, &args.subthread_ids)?;
                    let met = matches_wait_condition(&final_views, wait_all, settled_only);
                    return Ok(WaitResult { timed_out: !met, subthreads: final_views });
                }
                _ = disconnect.notified() => {
                    let final_views = self.load_wait_targets(project_id, parent_chat_id, &args.subthread_ids)?;
                    return Ok(WaitResult { timed_out: true, subthreads: final_views });
                }
                _ = self.shutdown.notified() => {
                    let final_views = self.load_wait_targets(project_id, parent_chat_id, &args.subthread_ids)?;
                    return Ok(WaitResult { timed_out: true, subthreads: final_views });
                }
            }
        }
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_waiters();
        let _ = self.tx.try_send(SupervisorCmd::Shutdown);
    }

    fn waiter_for(&self, parent_chat_id: &str) -> Arc<Notify> {
        let mut guard = self
            .waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entry(parent_chat_id.to_owned())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }

    fn load_wait_targets(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        filter_ids: &Option<Vec<String>>,
    ) -> Result<Vec<SubthreadView>, DelegationError> {
        let all =
            list_delegated_subthreads(&self.database, project_id, Some(parent_chat_id), false)
                .map_err(|_| {
                    DelegationError::new(DelegationErrorCode::Internal, "Failed to read sub-agents")
                })?;
        let harnesses = self
            .runner()
            .map(|r| r.admitted_harnesses())
            .unwrap_or_default();
        let selected: Vec<_> = if let Some(ids) = filter_ids {
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                let found = all
                    .iter()
                    .find(|s| &s.child_chat_id == id)
                    .cloned()
                    .ok_or_else(|| {
                        DelegationError::new(DelegationErrorCode::NotFound, "Sub-agent not found")
                    })?;
                out.push(found);
            }
            out
        } else {
            all
        };
        Ok(selected
            .into_iter()
            .map(|s| {
                let stalled = self.is_stalled(&s.child_chat_id);
                let (brand, model_name) = resolve_display(&s.binding_id, &s.model_id, &harnesses);
                summary_to_view(s, brand, model_name, stalled)
            })
            .collect())
    }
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
