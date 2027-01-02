use sage_core::sync::lock;
use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::database::Database;
use sage_workbench_store::{ReconcileReport, mark_descendants_orphaned};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::Instant;

use super::runner::{ChildRunner, DelegationNoticeSink, DispatchReceipt};
use super::spawn_approval::SpawnApprovalPolicy;
use super::watchdog::WatchdogTracker;
use super::wire::DelegationError;

pub(super) const SUPERVISOR_CHANNEL_CAPACITY: usize = 256;

pub(super) type SupervisorCommand = Box<dyn FnOnce(&mut DelegationSupervisor) + Send>;

pub struct DelegationSupervisor {
    pub(super) rx: mpsc::Receiver<SupervisorCommand>,
    pub(super) handle: DelegationHandle,
    pub(super) watchdog: WatchdogTracker,
    pub(super) pending_wakes: BTreeMap<Instant, Vec<(String, String)>>,
    pub(super) scheduled_parents: HashSet<(String, String)>,
    pub(super) wake_window: Duration,
    pub(super) stopped: bool,
}

#[derive(PartialEq, Eq)]
pub(super) enum FollowUp {
    None,
    Started,
    Failed,
}

#[derive(Clone)]
pub struct DelegationHandle {
    pub(super) tx: mpsc::Sender<SupervisorCommand>,
    pub(super) database: Database,
    pub(super) resync: Arc<AtomicBool>,
    pub(super) shutting_down: Arc<AtomicBool>,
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
        *lock(&self.runner) = Some(runner);
    }

    pub fn set_notice_sink(&self, sink: DelegationNoticeSink) {
        *lock(&self.notice_sink) = Some(sink);
    }

    pub fn set_spawn_approval_required(&self, required: bool) {
        self.spawn_approval.set_required(required);
    }

    pub fn runner(&self) -> Option<Arc<dyn ChildRunner>> {
        lock(&self.runner).clone()
    }

    pub fn is_stalled(&self, child_chat_id: &str) -> bool {
        lock(&self.stalled).contains(child_chat_id)
    }

    pub fn is_tracked_active_child(&self, child_chat_id: &str) -> bool {
        lock(&self.active_children).contains(child_chat_id)
    }

    pub(super) fn track_active_child(&self, child_chat_id: &str) {
        lock(&self.active_children).insert(child_chat_id.to_owned());
    }

    pub(super) fn untrack_active_child(&self, child_chat_id: &str) {
        lock(&self.active_children).remove(child_chat_id);
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub fn waiter_count(&self) -> usize {
        lock(&self.waiters).len()
    }

    fn tell(&self, work: impl FnOnce(&mut DelegationSupervisor) + Send + 'static) {
        if self.tx.try_send(Box::new(work)).is_err() {
            self.resync.store(true, Ordering::Release);
        }
    }

    async fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut DelegationSupervisor) -> T + Send + 'static,
    ) -> Result<T, DelegationError> {
        let (reply, answer) = oneshot::channel();
        let command: SupervisorCommand = Box::new(move |supervisor| {
            let _ = reply.send(work(supervisor));
        });
        self.tx
            .send(command)
            .await
            .map_err(|_| DelegationError::internal("Delegation supervisor unavailable"))?;
        answer
            .await
            .map_err(|_| DelegationError::internal("Delegation supervisor dropped reply"))
    }

    pub fn notify_turn_notice(&self, project_id: String, chat_id: String) {
        self.tell(move |supervisor| supervisor.on_turn_notice(&project_id, &chat_id));
    }

    pub fn notify_child_progress(&self, project_id: String, chat_id: String) {
        self.tell(move |supervisor| supervisor.on_child_progress(&project_id, &chat_id));
    }

    pub fn dispatch_queued(
        &self,
        project_id: String,
        child_chat_id: String,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        self.tell(move |supervisor| {
            supervisor.dispatch_queued(&project_id, &child_chat_id, prompt, access_mode);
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
        self.ask(move |supervisor| {
            supervisor.send_message(
                &project_id,
                &parent_chat_id,
                &child_chat_id,
                prompt,
                &delivery,
            )
        })
        .await?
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
        self.ask(move |supervisor| {
            supervisor.cancel_subthread(
                &project_id,
                &parent_chat_id,
                &child_chat_id,
                cascade,
                &reason,
                notify_parent,
            )
        })
        .await?
    }

    pub async fn cancel_descendants(
        &self,
        project_id: String,
        parent_chat_id: String,
        reason: String,
    ) -> Vec<String> {
        self.ask(move |supervisor| {
            supervisor.cancel_descendants(&project_id, &parent_chat_id, &reason)
        })
        .await
        .unwrap_or_default()
    }

    /// F8: cancel all active descendants via the runner and mark them orphaned
    /// before purging a parent chat from SQLite.
    pub async fn prepare_parent_chat_purge(
        &self,
        project_id: String,
        parent_chat_id: String,
    ) -> Vec<String> {
        let reason = "parentDeleted";
        let cancelled = self
            .cancel_descendants(project_id.clone(), parent_chat_id.clone(), reason.into())
            .await;
        let _ = sage_core::blocking::in_place(|| {
            mark_descendants_orphaned(&self.database, &project_id, &parent_chat_id, reason)
        });
        cancelled
    }

    pub async fn approve_spawn(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) -> Result<bool, DelegationError> {
        self.ask(move |supervisor| {
            supervisor.approve_spawn(&project_id, &parent_chat_id, &child_chat_id, allow_for_chat)
        })
        .await?
    }

    pub async fn decline_spawn(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) -> Result<bool, DelegationError> {
        let reason = "spawnDeclined".into();
        let (_, cancelled) = self
            .cancel_subthread(
                project_id,
                parent_chat_id,
                child_chat_id,
                false,
                reason,
                true,
            )
            .await?;
        Ok(!cancelled.is_empty())
    }

    pub async fn reconcile_on_startup(
        &self,
        missing_bindings: HashSet<String>,
    ) -> Option<ReconcileReport> {
        self.ask(move |supervisor| supervisor.reconcile_on_startup(&missing_bindings))
            .await
            .ok()
    }

    pub async fn reconcile_missing_bindings(
        &self,
        missing_bindings: HashSet<String>,
    ) -> Option<Vec<String>> {
        self.ask(move |supervisor| supervisor.reconcile_missing_bindings(&missing_bindings))
            .await
            .ok()
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn advance_clock(&self, delta: Duration) {
        let delta_ms = u64::try_from(delta.as_millis()).unwrap_or(u64::MAX);
        let _ = self
            .ask(move |supervisor| {
                let offset = &supervisor.handle.clock_offset_ms;
                offset.fetch_add(delta_ms, Ordering::AcqRel);
                supervisor.process_deadlines(supervisor.handle.now());
            })
            .await;
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn sync(&self) {
        let _ = self.ask(DelegationSupervisor::resync_if_asked).await;
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.shutdown.notify_waiters();
        let _ = self
            .tx
            .try_send(Box::new(|supervisor| supervisor.stopped = true));
    }
}
