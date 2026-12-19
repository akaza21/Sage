use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use std::time::Duration;

use sage_db::database::Database;
use sage_workbench_store::{
    get_delegated_subthread, is_delegated_child_or_parent, list_non_settled_subthreads,
    reconcile_delegation_on_startup,
};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::runner::{ChildOwnerRef, ChildRunner, DelegationNoticeSink};
use super::supervisor_handle::{DelegationHandle, SUPERVISOR_CHANNEL_CAPACITY, SupervisorCmd};
use super::supervisor_ops::{
    CancelSubthreadOp, SendMessageOp, cancel_child_subthread, cancel_parent_descendants,
    dispatch_queued_child, send_child_message,
};
use super::supervisor_turn::{
    apply_child_turn_notice, apply_watchdog_timeout, notify_parent_ui, notify_waiters,
    parent_turn_is_terminal, prune_waiter_if_idle, set_stalled,
};
use super::wake::{DeliveryOutcome, WAKE_BATCH_WINDOW, execute_parent_delivery};
use super::watchdog::{WatchdogActionKind, WatchdogTracker};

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
            runner: Arc::new(Mutex::new(runner)),
            notice_sink: Arc::new(Mutex::new(notice_sink)),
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

    pub async fn run(mut self) {
        loop {
            if self.handle.resync.swap(false, Ordering::AcqRel) {
                self.resync_non_settled();
            }
            let next_deadline = match (
                self.pending_wakes.keys().next().copied(),
                self.watchdog.next_deadline(),
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(when) = next_deadline {
                let sleep = tokio::time::sleep_until(when);
                tokio::pin!(sleep);
                tokio::select! {
                    cmd = self.rx.recv() => {
                        if !self.handle_cmd(cmd) {
                            break;
                        }
                    }
                    _ = &mut sleep => self.process_deadlines(Instant::now()),
                }
            } else {
                let cmd = self.rx.recv().await;
                if !self.handle_cmd(cmd) {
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
            SupervisorCmd::DispatchQueued {
                project_id,
                child_chat_id,
                prompt,
                access_mode,
            } => {
                if let Some(runner) = self.handle.runner()
                    && let Some(out) = dispatch_queued_child(
                        &self.handle.database,
                        runner.as_ref(),
                        &mut self.watchdog,
                        &project_id,
                        &child_chat_id,
                        prompt,
                        access_mode,
                    )
                {
                    if out.failed_and_wake {
                        notify_waiters(&self.handle, &out.parent_chat_id);
                        self.schedule_parent_wake(&project_id, &out.parent_chat_id);
                    }
                    notify_parent_ui(&self.handle, &project_id, &out.parent_chat_id);
                }
            }
            SupervisorCmd::SendMessage {
                project_id,
                parent_chat_id,
                child_chat_id,
                prompt,
                delivery,
                reply,
            } => {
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
                    },
                );
                let out = res.map(|(receipt, transitioned)| {
                    if transitioned {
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
                    for id in ids {
                        set_stalled(&self.handle, id, false);
                    }
                    notify_waiters(&self.handle, &parent_chat_id);
                    prune_waiter_if_idle(&self.handle, &project_id, &parent_chat_id);
                    if notify_parent {
                        self.schedule_parent_wake(&project_id, &parent_chat_id);
                    }
                    notify_parent_ui(&self.handle, &project_id, &parent_chat_id);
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
                    for id in &cancelled {
                        set_stalled(&self.handle, id, false);
                    }
                    notify_waiters(&self.handle, &parent_chat_id);
                    prune_waiter_if_idle(&self.handle, &project_id, &parent_chat_id);
                    notify_parent_ui(&self.handle, &project_id, &parent_chat_id);
                }
                let _ = reply.send(cancelled);
            }
            SupervisorCmd::Reconcile {
                missing_bindings,
                reply,
            } => {
                let report = reconcile_delegation_on_startup(&self.handle.database, |binding| {
                    missing_bindings.contains(binding)
                })
                .unwrap_or_default();
                let _ = reply.send(report);
            }
            SupervisorCmd::Shutdown => return false,
        }
        true
    }

    fn resync_non_settled(&mut self) {
        if let Ok(rows) = list_non_settled_subthreads(&self.handle.database, 64) {
            for (project_id, child_id) in rows {
                self.on_turn_notice(&project_id, &child_id);
            }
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
        if is_parent && parent_turn_is_terminal(&self.handle.database, project_id, chat_id) {
            if let Some(runner) = self.handle.runner() {
                let _ = execute_parent_delivery(
                    &self.handle.database,
                    runner.as_ref(),
                    project_id,
                    chat_id,
                );
            }
            notify_parent_ui(&self.handle, project_id, chat_id);
        }
    }

    fn reconcile_child_from_turn(&mut self, project_id: &str, child_chat_id: &str) {
        let Some(tr) = apply_child_turn_notice(
            &self.handle.database,
            &mut self.watchdog,
            project_id,
            child_chat_id,
        ) else {
            return;
        };
        if tr.clear_stalled {
            set_stalled(&self.handle, child_chat_id, false);
        }
        if tr.notify_waiters {
            notify_waiters(&self.handle, &tr.parent_chat_id);
        }
        if tr.settled {
            prune_waiter_if_idle(&self.handle, project_id, &tr.parent_chat_id);
        }
        if tr.schedule_wake {
            self.schedule_parent_wake(project_id, &tr.parent_chat_id);
        }
        if tr.notify_waiters || tr.settled || tr.schedule_wake {
            notify_parent_ui(&self.handle, project_id, &tr.parent_chat_id);
        }
    }

    fn schedule_parent_wake(&mut self, project_id: &str, parent_chat_id: &str) {
        let key = (project_id.to_owned(), parent_chat_id.to_owned());
        if !self.scheduled_parents.insert(key.clone()) {
            return;
        }
        let when = Instant::now() + self.wake_window;
        self.pending_wakes.entry(when).or_default().push(key);
    }

    fn process_deadlines(&mut self, now: Instant) {
        let due_wakes: Vec<Instant> = self.pending_wakes.range(..=now).map(|(k, _)| *k).collect();
        for ts in due_wakes {
            if let Some(parents) = self.pending_wakes.remove(&ts) {
                for (project_id, parent_chat_id) in parents {
                    self.scheduled_parents
                        .remove(&(project_id.clone(), parent_chat_id.clone()));
                    if let Some(runner) = self.handle.runner()
                        && matches!(
                            execute_parent_delivery(
                                &self.handle.database,
                                runner.as_ref(),
                                &project_id,
                                &parent_chat_id,
                            ),
                            Ok(DeliveryOutcome::StartedTurn { .. }
                                | DeliveryOutcome::Steered { .. }
                                | DeliveryOutcome::Capped { .. })
                        )
                    {
                        notify_parent_ui(&self.handle, &project_id, &parent_chat_id);
                    }
                }
            }
        }
        for action in self.watchdog.poll_expired(now) {
            match action.kind {
                WatchdogActionKind::MarkStalled => {
                    set_stalled(&self.handle, &action.child_chat_id, true);
                    if let Ok(Some(s)) = get_delegated_subthread(
                        &self.handle.database,
                        &action.project_id,
                        &action.child_chat_id,
                    ) {
                        notify_parent_ui(&self.handle, &action.project_id, &s.parent_chat_id);
                    }
                }
                WatchdogActionKind::Timeout => {
                    set_stalled(&self.handle, &action.child_chat_id, false);
                    if let Some(runner) = self.handle.runner() {
                        let _ = runner.cancel(ChildOwnerRef {
                            project_id: action.project_id.clone(),
                            chat_id: action.child_chat_id.clone(),
                        });
                    }
                    if let Some(parent_id) = apply_watchdog_timeout(
                        &self.handle.database,
                        &action.project_id,
                        &action.child_chat_id,
                    ) {
                        notify_waiters(&self.handle, &parent_id);
                        prune_waiter_if_idle(&self.handle, &action.project_id, &parent_id);
                        self.schedule_parent_wake(&action.project_id, &parent_id);
                        notify_parent_ui(&self.handle, &action.project_id, &parent_id);
                    }
                }
            }
        }
    }
}
