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
use sage_workbench_store::{
    RedispatchChild, is_delegated_child_or_parent, list_non_settled_subthreads,
    list_queued_redispatch, reconcile_delegation_on_startup,
};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::runner::{ChildRunner, DelegationNoticeSink};
use super::spawn_approval::{SpawnApprovalPolicy, approve_spawn_in_store};
use super::supervisor_handle::{DelegationHandle, SUPERVISOR_CHANNEL_CAPACITY, SupervisorCmd};
use super::supervisor_ops::{
    CancelSubthreadOp, SendMessageOp, cancel_child_subthread, cancel_parent_descendants,
    dispatch_queued_child, send_child_message,
};
use super::supervisor_turn::{
    apply_child_progress, deliver_parent_wake, finish_cancelled_children,
    handle_parent_terminal_turn, notify_parent_ui, notify_waiters, poll_watchdog_deadlines,
    reconcile_child_turn, set_stalled,
};
use super::wake::WAKE_BATCH_WINDOW;
use super::watchdog::WatchdogTracker;

pub struct DelegationSupervisor {
    rx: mpsc::Receiver<SupervisorCmd>,
    handle: DelegationHandle,
    watchdog: WatchdogTracker,
    pending_wakes: BTreeMap<Instant, Vec<(String, String)>>,
    scheduled_parents: HashSet<(String, String)>,
    wake_window: Duration,
}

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
        };
        (supervisor, handle)
    }

    fn now(&self) -> Instant {
        self.handle.now()
    }

    pub async fn run(mut self) {
        loop {
            if self.handle.resync.swap(false, Ordering::AcqRel) {
                sage_core::blocking::in_place(|| self.resync_non_settled());
            }
            let next_virtual = match (
                self.pending_wakes.keys().next().copied(),
                self.watchdog.next_deadline(),
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(when) = next_virtual {
                let sleep = tokio::time::sleep_until(self.handle.real_deadline(when));
                tokio::pin!(sleep);
                tokio::select! {
                    cmd = self.rx.recv() => {
                        if !sage_core::blocking::in_place(|| self.handle_cmd(cmd)) {
                            break;
                        }
                    }
                    _ = &mut sleep => {
                        let now = self.now();
                        sage_core::blocking::in_place(|| self.process_deadlines(now));
                    }
                }
            } else {
                let cmd = self.rx.recv().await;
                if !sage_core::blocking::in_place(|| self.handle_cmd(cmd)) {
                    break;
                }
            }
        }
        self.handle.shutdown.notify_waiters();
    }

    fn handle_cmd(&mut self, cmd: Option<SupervisorCmd>) -> bool {
        let Some(cmd) = cmd else {
            return false;
        };
        match cmd {
            SupervisorCmd::TurnNotice {
                project_id,
                chat_id,
            } => self.on_turn_notice(&project_id, &chat_id),
            SupervisorCmd::ChildProgress {
                project_id,
                chat_id,
            } => {
                let now = self.now();
                if apply_child_progress(
                    &self.handle.database,
                    &mut self.watchdog,
                    &project_id,
                    &chat_id,
                    now,
                ) {
                    set_stalled(&self.handle, &chat_id, false);
                }
            }
            SupervisorCmd::DispatchQueued {
                project_id,
                child_chat_id,
                prompt,
                access_mode,
            } => self.dispatch_queued_now(&project_id, &child_chat_id, prompt, access_mode),
            SupervisorCmd::SendMessage {
                project_id,
                parent_chat_id,
                child_chat_id,
                prompt,
                delivery,
                reply,
            } => {
                let now = self.now();
                let res = send_child_message(
                    &self.handle.database,
                    self.handle.runner(),
                    &mut self.watchdog,
                    SendMessageOp {
                        project_id: &project_id,
                        parent_chat_id: &parent_chat_id,
                        child_chat_id: &child_chat_id,
                        prompt,
                        delivery: &delivery,
                        now,
                    },
                );
                let out = res.map(|(receipt, transitioned)| {
                    if transitioned {
                        self.handle.track_active_child(&child_chat_id);
                        notify_parent_ui(&self.handle, &project_id, &parent_chat_id);
                    }
                    receipt
                });
                let _ = reply.send(out);
            }
            SupervisorCmd::CancelSubthread {
                project_id,
                parent_chat_id,
                child_chat_id,
                cascade,
                reason,
                notify_parent,
                reply,
            } => {
                let res = cancel_child_subthread(
                    &self.handle.database,
                    self.handle.runner(),
                    &mut self.watchdog,
                    CancelSubthreadOp {
                        project_id: &project_id,
                        parent_chat_id: &parent_chat_id,
                        child_chat_id: &child_chat_id,
                        cascade,
                        reason: &reason,
                        notify_parent,
                    },
                );
                if let Ok((_, ref ids)) = res
                    && !ids.is_empty()
                {
                    finish_cancelled_children(&self.handle, &project_id, &parent_chat_id, ids);
                    if notify_parent {
                        self.schedule_parent_wake(&project_id, &parent_chat_id);
                    }
                }
                let _ = reply.send(res);
            }
            SupervisorCmd::CancelDescendants {
                project_id,
                parent_chat_id,
                reason,
                reply,
            } => {
                let cancelled = cancel_parent_descendants(
                    &self.handle.database,
                    self.handle.runner(),
                    &mut self.watchdog,
                    &project_id,
                    &parent_chat_id,
                    &reason,
                );
                if !cancelled.is_empty() {
                    finish_cancelled_children(
                        &self.handle,
                        &project_id,
                        &parent_chat_id,
                        &cancelled,
                    );
                }
                let _ = reply.send(cancelled);
            }
            SupervisorCmd::ApproveSpawn {
                project_id,
                parent_chat_id,
                child_chat_id,
                allow_for_chat,
                reply,
            } => {
                let res = approve_spawn_in_store(
                    &self.handle.database,
                    &self.handle.spawn_approval,
                    &project_id,
                    &parent_chat_id,
                    &child_chat_id,
                    allow_for_chat,
                );
                if matches!(res, Ok(true)) {
                    self.resync_non_settled();
                    notify_parent_ui(&self.handle, &project_id, &parent_chat_id);
                }
                let _ = reply.send(res);
            }
            SupervisorCmd::Reconcile {
                missing_bindings,
                reply,
            } => {
                let report = reconcile_delegation_on_startup(&self.handle.database, |binding| {
                    missing_bindings.contains(binding)
                })
                .unwrap_or_default();
                for child in &report.redispatch_queued {
                    self.redispatch_child(child);
                }
                let _ = reply.send(report);
            }
            SupervisorCmd::ReconcileMissingBindings {
                missing_bindings,
                reply,
            } => {
                let ids = super::supervisor_queue::reconcile_missing_bindings_and_notify(
                    &self.handle,
                    &mut self.watchdog,
                    &missing_bindings,
                );
                let _ = reply.send(ids);
            }
            #[cfg(any(test, debug_assertions, feature = "test-support"))]
            SupervisorCmd::AdvanceClock { delta, reply } => {
                let delta_ms = u64::try_from(delta.as_millis()).unwrap_or(u64::MAX);
                self.handle
                    .clock_offset_ms
                    .fetch_add(delta_ms, Ordering::AcqRel);
                self.process_deadlines(self.now());
                let _ = reply.send(());
            }
            #[cfg(any(test, debug_assertions, feature = "test-support"))]
            SupervisorCmd::Sync { reply } => {
                if self.handle.resync.swap(false, Ordering::AcqRel) {
                    self.resync_non_settled();
                }
                let _ = reply.send(());
            }
            SupervisorCmd::Shutdown => return false,
        }
        true
    }

    fn dispatch_queued_now(
        &mut self,
        project_id: &str,
        child_chat_id: &str,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        let now = self.now();
        if let Some(runner) = self.handle.runner()
            && let Some(out) = dispatch_queued_child(
                &self.handle.database,
                runner.as_ref(),
                &mut self.watchdog,
                project_id,
                child_chat_id,
                prompt,
                access_mode,
                now,
            )
        {
            if out.started {
                self.handle.track_active_child(child_chat_id);
            }
            if out.failed_and_wake {
                notify_waiters(&self.handle, &out.parent_chat_id);
                self.schedule_parent_wake(project_id, &out.parent_chat_id);
            }
            notify_parent_ui(&self.handle, project_id, &out.parent_chat_id);
        }
    }

    fn redispatch_child(&mut self, child: &RedispatchChild) {
        let mode =
            super::parse_access_mode(&child.access_mode).unwrap_or(SessionAccessMode::ReadOnly);
        self.dispatch_queued_now(
            &child.project_id,
            &child.child_chat_id,
            child.initial_prompt.clone(),
            mode,
        );
    }

    fn resync_non_settled(&mut self) {
        for child in list_queued_redispatch(&self.handle.database, 64).unwrap_or_default() {
            self.redispatch_child(&child);
        }
        for (project_id, child_id) in
            list_non_settled_subthreads(&self.handle.database, 64).unwrap_or_default()
        {
            self.on_turn_notice(&project_id, &child_id);
        }
    }

    fn on_turn_notice(&mut self, project_id: &str, chat_id: &str) {
        let Ok((is_child, is_parent)) =
            is_delegated_child_or_parent(&self.handle.database, project_id, chat_id)
        else {
            return;
        };
        if is_child {
            self.reconcile_child_from_turn(project_id, chat_id);
        }
        if is_parent {
            handle_parent_terminal_turn(&self.handle, project_id, chat_id);
        }
    }

    fn reconcile_child_from_turn(&mut self, project_id: &str, child_chat_id: &str) {
        let now = self.now();
        if let Some(parent_chat_id) = reconcile_child_turn(
            &self.handle,
            &mut self.watchdog,
            project_id,
            child_chat_id,
            now,
        ) {
            self.schedule_parent_wake(project_id, &parent_chat_id);
        }
    }

    fn schedule_parent_wake(&mut self, project_id: &str, parent_chat_id: &str) {
        let key = (project_id.to_owned(), parent_chat_id.to_owned());
        if !self.scheduled_parents.insert(key.clone()) {
            return;
        }
        let when = self.now() + self.wake_window;
        self.pending_wakes.entry(when).or_default().push(key);
    }

    fn process_deadlines(&mut self, now: Instant) {
        let due_wakes: Vec<Instant> = self.pending_wakes.range(..=now).map(|(k, _)| *k).collect();
        for ts in due_wakes {
            if let Some(parents) = self.pending_wakes.remove(&ts) {
                for (project_id, parent_chat_id) in parents {
                    self.scheduled_parents
                        .remove(&(project_id.clone(), parent_chat_id.clone()));
                    deliver_parent_wake(&self.handle, &project_id, &parent_chat_id);
                }
            }
        }
        for (project_id, parent_id) in
            poll_watchdog_deadlines(&self.handle, &mut self.watchdog, now)
        {
            self.schedule_parent_wake(&project_id, &parent_id);
        }
    }
}
