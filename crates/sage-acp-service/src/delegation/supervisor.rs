use std::collections::{BTreeMap, HashMap, HashSet};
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
use super::supervisor_handle::{DelegationHandle, SUPERVISOR_CHANNEL_CAPACITY, SupervisorCmd};
use super::supervisor_ops::{
    CancelSubthreadOp, SendMessageOp, cancel_child_subthread, cancel_parent_descendants,
    dispatch_queued_child, send_child_message,
};
use super::supervisor_turn::{
    apply_child_progress, apply_child_turn_notice, apply_watchdog_action, deliver_parent_wake,
    notify_parent_ui, notify_waiters, parent_turn_is_terminal, prune_waiter_if_idle, set_stalled,
};
use super::wake::{WAKE_BATCH_WINDOW, execute_parent_delivery};
use super::watchdog::WatchdogTracker;

pub struct DelegationSupervisor {
    rx: mpsc::Receiver<SupervisorCmd>,
    handle: DelegationHandle,
    watchdog: WatchdogTracker,
    pending_wakes: BTreeMap<Instant, Vec<(String, String)>>,
    scheduled_parents: HashSet<(String, String)>,
    wake_window: Duration,
    clock_offset: Duration,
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
        };
        let supervisor = Self {
            rx,
            handle: handle.clone(),
            watchdog: WatchdogTracker::default(),
            pending_wakes: BTreeMap::new(),
            scheduled_parents: HashSet::new(),
            wake_window,
            clock_offset: Duration::ZERO,
        };
        (supervisor, handle)
    }

    fn now(&self) -> Instant {
        Instant::now() + self.clock_offset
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
                let real_when = when
                    .checked_sub(self.clock_offset)
                    .unwrap_or_else(Instant::now);
                let sleep = tokio::time::sleep_until(real_when);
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
                    self.finish_cancelled(&project_id, &parent_chat_id, ids, notify_parent);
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
                    self.finish_cancelled(&project_id, &parent_chat_id, &cancelled, false);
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
                for child in &report.redispatch_queued {
                    self.redispatch_child(child);
                }
                let _ = reply.send(report);
            }
            SupervisorCmd::AdvanceClock { delta, reply } => {
                self.clock_offset += delta;
                self.process_deadlines(self.now());
                let _ = reply.send(());
            }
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
        let access_mode =
            super::parse_access_mode(&child.access_mode).unwrap_or(SessionAccessMode::ReadOnly);
        self.dispatch_queued_now(
            &child.project_id,
            &child.child_chat_id,
            child.initial_prompt.clone(),
            access_mode,
        );
    }

    fn finish_cancelled(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        ids: &[String],
        notify_parent: bool,
    ) {
        for id in ids {
            set_stalled(&self.handle, id, false);
            self.handle.untrack_active_child(id);
        }
        notify_waiters(&self.handle, parent_chat_id);
        prune_waiter_if_idle(&self.handle, project_id, parent_chat_id);
        if notify_parent {
            self.schedule_parent_wake(project_id, parent_chat_id);
        }
        notify_parent_ui(&self.handle, project_id, parent_chat_id);
    }

    fn resync_non_settled(&mut self) {
        if let Ok(queued) = list_queued_redispatch(&self.handle.database, 64) {
            for child in queued {
                self.redispatch_child(&child);
            }
        }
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
        let now = self.now();
        let Some(tr) = apply_child_turn_notice(
            &self.handle.database,
            &mut self.watchdog,
            project_id,
            child_chat_id,
            now,
        ) else {
            return;
        };
        if tr.running {
            self.handle.track_active_child(child_chat_id);
        } else if tr.settled {
            self.handle.untrack_active_child(child_chat_id);
        }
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
        for action in self.watchdog.poll_expired(now) {
            if let Some((project_id, parent_id)) = apply_watchdog_action(&self.handle, action) {
                self.schedule_parent_wake(&project_id, &parent_id);
            }
        }
    }
}
