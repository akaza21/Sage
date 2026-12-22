use std::collections::{HashMap, HashSet};
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::database::Database;
use sage_workbench_store::{ReconcileReport, mark_descendants_orphaned};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::Instant;

use super::runner::{ChildRunner, DelegationNoticeSink, DispatchReceipt};
use super::spawn_approval::SpawnApprovalPolicy;
use super::supervisor_wait::{WaitCancelToken, WaitContext, wait_for_subthreads};
use super::wire::{DelegationError, DelegationErrorCode, WaitArgs, WaitResult};

pub(super) const SUPERVISOR_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug)]
pub(super) enum SupervisorCmd {
    TurnNotice {
        project_id: String,
        chat_id: String,
    },
    ChildProgress {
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
    ApproveSpawn {
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
        reply: oneshot::Sender<Result<bool, DelegationError>>,
    },
    Reconcile {
        missing_bindings: HashSet<String>,
        reply: oneshot::Sender<ReconcileReport>,
    },
    ReconcileMissingBindings {
        missing_bindings: HashSet<String>,
        reply: oneshot::Sender<Vec<String>>,
    },
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    AdvanceClock {
        delta: Duration,
        reply: oneshot::Sender<()>,
    },
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    Sync {
        reply: oneshot::Sender<()>,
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
    pub(super) active_children: Arc<Mutex<HashSet<String>>>,
    pub(super) runner: Arc<Mutex<Option<Arc<dyn ChildRunner>>>>,
    pub(super) notice_sink: Arc<Mutex<Option<DelegationNoticeSink>>>,
    pub(super) spawn_approval: Arc<SpawnApprovalPolicy>,
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub(super) clock_offset_ms: Arc<AtomicU64>,
}

impl DelegationHandle {
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub(super) fn now(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.clock_offset_ms.load(Ordering::Acquire))
    }

    #[cfg(not(any(test, debug_assertions, feature = "test-support")))]
    pub(super) fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub(super) fn real_deadline(&self, when: Instant) -> Instant {
        let offset = Duration::from_millis(self.clock_offset_ms.load(Ordering::Acquire));
        when.checked_sub(offset).unwrap_or_else(Instant::now)
    }

    #[cfg(not(any(test, debug_assertions, feature = "test-support")))]
    pub(super) fn real_deadline(&self, when: Instant) -> Instant {
        when
    }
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

    pub fn is_tracked_active_child(&self, child_chat_id: &str) -> bool {
        self.active_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(child_chat_id)
    }

    pub(super) fn track_active_child(&self, child_chat_id: &str) {
        self.active_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(child_chat_id.to_owned());
    }

    pub(super) fn untrack_active_child(&self, child_chat_id: &str) {
        self.active_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(child_chat_id);
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub fn waiter_count(&self) -> usize {
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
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

    pub fn notify_child_progress(&self, project_id: String, chat_id: String) {
        if self
            .tx
            .try_send(SupervisorCmd::ChildProgress {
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
        if self
            .tx
            .try_send(SupervisorCmd::DispatchQueued {
                project_id,
                child_chat_id,
                prompt,
                access_mode,
            })
            .is_err()
        {
            self.resync.store(true, Ordering::Release);
        }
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

    /// F8: cancel all active descendants via the runner and mark them orphaned
    /// before purging a parent chat from SQLite.
    pub async fn prepare_parent_chat_purge(
        &self,
        project_id: String,
        parent_chat_id: String,
    ) -> Vec<String> {
        let cancelled = self
            .cancel_descendants(
                project_id.clone(),
                parent_chat_id.clone(),
                "parentDeleted".into(),
            )
            .await;
        let _ = sage_core::blocking::in_place(|| {
            mark_descendants_orphaned(
                &self.database,
                &project_id,
                &parent_chat_id,
                "parentDeleted",
            )
        });
        cancelled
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

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn advance_clock(&self, delta: Duration) {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(SupervisorCmd::AdvanceClock { delta, reply: tx })
            .await
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn sync(&self) {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(SupervisorCmd::Sync { reply: tx })
            .await
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    pub async fn wait_for(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        args: &WaitArgs,
        disconnect: Arc<WaitCancelToken>,
    ) -> Result<WaitResult, DelegationError> {
        let ctx = WaitContext {
            database: &self.database,
            waiters: &self.waiters,
            stalled: &self.stalled,
            shutdown: &self.shutdown,
            runner: self.runner(),
        };
        wait_for_subthreads(ctx, project_id, parent_chat_id, args, disconnect).await
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_waiters();
        let _ = self.tx.try_send(SupervisorCmd::Shutdown);
    }
}
