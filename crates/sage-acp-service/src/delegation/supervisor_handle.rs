use sage_core::blocking::in_place;
use sage_core::sync::lock;
use std::collections::{HashMap, HashSet};
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::database::Database;
use sage_workbench_store::{
    ReconcileReport, SubthreadState, SubthreadTransition, WaitReason, cancel_descendants_in_store,
    cancel_subthread_cascade, get_delegated_subthread, mark_descendants_orphaned, move_subthread,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::runner::{ChildRunner, DelegationNotice, DelegationNoticeSink};
use super::spawn_approval::SpawnApprovalPolicy;
use super::watchdog::WatchdogTracker;
use super::wire::DelegationError;

const SUPERVISOR_CHANNEL_CAPACITY: usize = 256;

pub(super) type SupervisorCommand = Box<dyn FnOnce(&mut DelegationSupervisor) + Send>;

pub struct DelegationSupervisor {
    pub(super) rx: mpsc::Receiver<SupervisorCommand>,
    pub(super) handle: DelegationHandle,
    pub(super) watchdog: WatchdogTracker,
    pub(super) pending_wakes: HashMap<(String, String), Instant>,
    pub(super) stopped: bool,
}

#[derive(Clone)]
pub struct DelegationHandle {
    tx: mpsc::Sender<SupervisorCommand>,
    pub(super) database: Database,
    pub(super) shared: Arc<Shared>,
}

#[derive(Default)]
pub(super) struct Shared {
    pub(super) resync: AtomicBool,
    /// Tells every open wait to look again; holds `true` once the supervisor has stopped.
    pub(super) changed: watch::Sender<bool>,
    /// The children that run now, and whether each has gone silent.
    running: Mutex<HashMap<String, bool>>,
    runner: Mutex<Option<Arc<dyn ChildRunner>>>,
    notice_sink: Mutex<Option<DelegationNoticeSink>>,
    pub(super) spawn_approval: SpawnApprovalPolicy,
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    clock_offset_ms: AtomicU64,
}

impl DelegationSupervisor {
    pub fn new(database: Database, runner: Option<Arc<dyn ChildRunner>>) -> Self {
        let (tx, rx) = mpsc::channel(SUPERVISOR_CHANNEL_CAPACITY);
        let shared = Arc::new(Shared {
            runner: Mutex::new(runner),
            ..Shared::default()
        });
        Self {
            rx,
            handle: DelegationHandle {
                tx,
                database,
                shared,
            },
            watchdog: WatchdogTracker::default(),
            pending_wakes: HashMap::new(),
            stopped: false,
        }
    }

    pub fn handle(&self) -> DelegationHandle {
        self.handle.clone()
    }
}

impl DelegationHandle {
    pub(super) fn now(&self) -> Instant {
        #[cfg(any(test, debug_assertions, feature = "test-support"))]
        let offset = self.shared.clock_offset_ms.load(Ordering::Acquire);
        #[cfg(not(any(test, debug_assertions, feature = "test-support")))]
        let offset = 0;
        Instant::now() + Duration::from_millis(offset)
    }

    pub fn set_runner(&self, runner: Arc<dyn ChildRunner>) {
        *lock(&self.shared.runner) = Some(runner);
    }

    pub fn set_notice_sink(&self, sink: DelegationNoticeSink) {
        *lock(&self.shared.notice_sink) = Some(sink);
    }

    pub fn set_spawn_approval_required(&self, required: bool) {
        self.shared.spawn_approval.set_required(required);
    }

    pub fn runner(&self) -> Option<Arc<dyn ChildRunner>> {
        lock(&self.shared.runner).clone()
    }

    pub fn is_stalled(&self, child: &str) -> bool {
        lock(&self.shared.running).get(child) == Some(&true)
    }

    pub(super) fn is_running(&self, child: &str) -> bool {
        lock(&self.shared.running).contains_key(child)
    }

    pub(super) fn set_running(&self, child: &str) {
        lock(&self.shared.running).insert(child.to_owned(), false);
    }

    pub(super) fn set_stalled(&self, child: &str, stalled: bool) {
        if let Some(running) = lock(&self.shared.running).get_mut(child) {
            *running = stalled;
        }
    }

    pub(super) fn set_ended(&self, child: &str) {
        lock(&self.shared.running).remove(child);
    }

    pub(super) fn notify_waiters(&self) {
        self.shared.changed.send_modify(|_| {});
    }

    pub(super) fn refresh_parent(&self, project: &str, parent: &str) {
        let sink = lock(&self.shared.notice_sink).clone();
        if let Some(sink) = sink {
            sink(DelegationNotice {
                project_id: project.to_owned(),
                parent_chat_id: parent.to_owned(),
            });
        }
    }

    pub(super) fn tell_parent(&self, project: &str, parent: &str) {
        self.notify_waiters();
        self.refresh_parent(project, parent);
    }

    fn tell(&self, work: impl FnOnce(&mut DelegationSupervisor) + Send + 'static) {
        if self.tx.try_send(Box::new(work)).is_err() {
            self.shared.resync.store(true, Ordering::Release);
        }
    }

    pub(super) async fn ask<T: Send + 'static>(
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

    pub fn notify_turn_notice(&self, project: String, chat: String) {
        self.tell(move |supervisor| supervisor.on_turn_notice(&project, &chat));
    }

    pub fn notify_child_progress(&self, project: String, child: String) {
        self.tell(move |supervisor| supervisor.on_child_progress(&project, &child));
    }

    pub fn dispatch_queued(
        &self,
        project: String,
        child: String,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        self.tell(move |supervisor| {
            supervisor.dispatch_queued(&project, &child, prompt, access_mode);
        });
    }

    pub async fn cancel_subthread(
        &self,
        project: String,
        parent: String,
        child: String,
        cascade: bool,
        reason: String,
        notify_parent: bool,
    ) -> Result<(bool, Vec<String>), DelegationError> {
        self.ask(move |supervisor| {
            let outcome = cancel_subthread_cascade(
                &supervisor.handle.database,
                &project,
                &parent,
                &child,
                &reason,
                cascade,
                notify_parent,
            )
            .map_err(|_| DelegationError::internal("Cancel failed"))?
            .ok_or_else(DelegationError::not_found)?;
            supervisor.finish_cancelled(&project, &parent, &outcome.cancelled_ids);
            if notify_parent && !outcome.cancelled_ids.is_empty() {
                supervisor.schedule_parent_wake(&project, &parent);
            }
            Ok((outcome.already_settled, outcome.cancelled_ids))
        })
        .await?
    }

    pub async fn cancel_descendants(
        &self,
        project: String,
        parent: String,
        reason: String,
    ) -> Vec<String> {
        self.ask(move |supervisor| {
            let database = &supervisor.handle.database;
            let cancelled = cancel_descendants_in_store(database, &project, &parent, &reason)
                .unwrap_or_default();
            supervisor.finish_cancelled(&project, &parent, &cancelled);
            cancelled
        })
        .await
        .unwrap_or_default()
    }

    /// F8: cancel all active descendants via the runner and mark them orphaned
    /// before purging a parent chat from SQLite.
    pub async fn prepare_parent_chat_purge(&self, project: String, parent: String) -> Vec<String> {
        let reason = "parentDeleted";
        let cancelled = self
            .cancel_descendants(project.clone(), parent.clone(), reason.into())
            .await;
        let _ = in_place(|| mark_descendants_orphaned(&self.database, &project, &parent, reason));
        cancelled
    }

    pub async fn approve_spawn(
        &self,
        project: String,
        parent: String,
        child: String,
        allow_for_chat: bool,
    ) -> Result<bool, DelegationError> {
        self.ask(move |supervisor| {
            let handle = &supervisor.handle;
            let waiting = get_delegated_subthread(&handle.database, &project, &child)?
                .filter(|child| child.parent_chat_id == parent)
                .ok_or_else(DelegationError::not_found)?;
            if waiting.state != SubthreadState::Queued
                || waiting.wait_reason != Some(WaitReason::SpawnApproval)
            {
                return Ok(false);
            }
            if allow_for_chat {
                let policy = &handle.shared.spawn_approval;
                policy.allow_for_chat(&project, &parent);
            }
            let approved =
                SubthreadTransition::new(&[SubthreadState::Queued], SubthreadState::Queued);
            let moved = move_subthread(&handle.database, &project, &child, approved)
                .map_err(|_| DelegationError::internal("Store write failed"))?;
            if moved.is_some() {
                supervisor.resync_non_settled();
                supervisor.handle.refresh_parent(&project, &parent);
            }
            Ok(moved.is_some())
        })
        .await?
    }

    pub async fn decline_spawn(
        &self,
        project: String,
        parent: String,
        child: String,
    ) -> Result<bool, DelegationError> {
        let reason = "spawnDeclined".into();
        let declined = self.cancel_subthread(project, parent, child, false, reason, true);
        Ok(!declined.await?.1.is_empty())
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
    pub fn waiter_count(&self) -> usize {
        self.shared.changed.receiver_count()
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn advance_clock(&self, delta: Duration) {
        let delta_ms = u64::try_from(delta.as_millis()).unwrap_or(u64::MAX);
        let _ = self
            .ask(move |supervisor| {
                let offset = &supervisor.handle.shared.clock_offset_ms;
                offset.fetch_add(delta_ms, Ordering::AcqRel);
                supervisor.process_deadlines();
            })
            .await;
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub async fn sync(&self) {
        let _ = self.ask(DelegationSupervisor::resync_if_asked).await;
    }

    pub fn shutdown(&self) {
        self.shared.changed.send_replace(true);
        self.tell(|supervisor| supervisor.stopped = true);
    }
}
