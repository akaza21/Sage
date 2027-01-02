use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_db::database::Database;
use sage_workbench_store::{
    ReconcileReport, RedispatchChild, is_delegated_child_or_parent, list_non_settled_subthreads,
    list_queued_redispatch, reconcile_delegation_on_startup,
};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::runner::{ChildRunner, DelegationNoticeSink};
use super::spawn_approval::SpawnApprovalPolicy;
use super::supervisor_handle::{
    DelegationHandle, DelegationSupervisor, SUPERVISOR_CHANNEL_CAPACITY,
};
use super::supervisor_ops::stored_access;
use super::wake::WAKE_BATCH_WINDOW;
use super::watchdog::WatchdogTracker;

impl DelegationSupervisor {
    pub fn new(
        database: Database,
        runner: Option<Arc<dyn ChildRunner>>,
        notice_sink: Option<DelegationNoticeSink>,
    ) -> (Self, DelegationHandle) {
        Self::with_wake_window(database, runner, notice_sink, WAKE_BATCH_WINDOW)
    }

    pub fn with_wake_window(
        database: Database,
        runner: Option<Arc<dyn ChildRunner>>,
        notice_sink: Option<DelegationNoticeSink>,
        wake_window: Duration,
    ) -> (Self, DelegationHandle) {
        let (tx, rx) = mpsc::channel(SUPERVISOR_CHANNEL_CAPACITY);
        let handle = DelegationHandle {
            tx,
            database,
            resync: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            shutdown: Arc::new(Notify::new()),
            waiters: Arc::new(Mutex::new(HashMap::new())),
            stalled: Arc::new(Mutex::new(HashSet::new())),
            active_children: Arc::new(Mutex::new(HashSet::new())),
            runner: Arc::new(Mutex::new(runner)),
            notice_sink: Arc::new(Mutex::new(notice_sink)),
            spawn_approval: Arc::new(SpawnApprovalPolicy::default()),
            #[cfg(any(test, debug_assertions, feature = "test-support"))]
            clock_offset_ms: Arc::new(AtomicU64::new(0)),
        };
        let supervisor = Self {
            rx,
            handle: handle.clone(),
            watchdog: WatchdogTracker::default(),
            pending_wakes: BTreeMap::new(),
            scheduled_parents: HashSet::new(),
            wake_window,
            stopped: false,
        };
        (supervisor, handle)
    }

    pub async fn run(mut self) {
        while !self.stopped && !self.handle.is_shutting_down() {
            sage_core::blocking::in_place(|| self.resync_if_asked());
            let next_wake = self.pending_wakes.keys().next().copied();
            let next = next_wake.into_iter().chain(self.watchdog.next_deadline());
            let deadline = next.min().map(|when| self.handle.real_deadline(when));
            let due = async {
                match deadline {
                    Some(when) => tokio::time::sleep_until(when).await,
                    None => std::future::pending().await,
                }
            };
            let shutdown_notified = self.handle.shutdown.notified();
            if self.handle.is_shutting_down() {
                break;
            }
            tokio::select! {
                biased;
                () = shutdown_notified => break,
                command = self.rx.recv() => {
                    let Some(command) = command else { break };
                    sage_core::blocking::in_place(|| command(&mut self));
                }
                () = due => {
                    let now = self.handle.now();
                    sage_core::blocking::in_place(|| self.process_deadlines(now));
                }
            }
        }
        self.handle.shutdown.notify_waiters();
    }

    pub(super) fn resync_if_asked(&mut self) {
        if self.handle.resync.swap(false, Ordering::AcqRel) {
            self.resync_non_settled();
        }
    }

    pub(super) fn reconcile_on_startup(
        &mut self,
        missing_bindings: &HashSet<String>,
    ) -> ReconcileReport {
        let report = reconcile_delegation_on_startup(&self.handle.database, |binding| {
            missing_bindings.contains(binding)
        })
        .unwrap_or_default();
        for child in &report.redispatch_queued {
            self.redispatch_child(child);
        }
        report
    }

    fn redispatch_child(&mut self, child: &RedispatchChild) {
        self.dispatch_queued(
            &child.project_id,
            &child.child_chat_id,
            child.initial_prompt.clone(),
            stored_access(&child.access_mode),
        );
    }

    pub(super) fn resync_non_settled(&mut self) {
        for child in list_queued_redispatch(&self.handle.database, 64).unwrap_or_default() {
            self.redispatch_child(&child);
        }
        for (project_id, child_id) in
            list_non_settled_subthreads(&self.handle.database, 64).unwrap_or_default()
        {
            self.on_turn_notice(&project_id, &child_id);
        }
    }

    pub(super) fn on_turn_notice(&mut self, project_id: &str, chat_id: &str) {
        let Ok((is_child, is_parent)) =
            is_delegated_child_or_parent(&self.handle.database, project_id, chat_id)
        else {
            return;
        };
        if is_child {
            self.reconcile_child(project_id, chat_id);
        }
        if is_parent {
            self.handle.on_parent_turn(project_id, chat_id);
        }
    }

    pub(super) fn schedule_parent_wake(&mut self, project_id: &str, parent_chat_id: &str) {
        let key = (project_id.to_owned(), parent_chat_id.to_owned());
        if self.scheduled_parents.insert(key.clone()) {
            let when = self.handle.now() + self.wake_window;
            self.pending_wakes.entry(when).or_default().push(key);
        }
    }

    pub(super) fn process_deadlines(&mut self, now: Instant) {
        while let Some(due) = self
            .pending_wakes
            .first_entry()
            .filter(|due| *due.key() <= now)
        {
            for parent in due.remove() {
                self.scheduled_parents.remove(&parent);
                self.handle.deliver_parent_wake(&parent.0, &parent.1);
            }
        }
        self.poll_watchdog(now);
    }
}
