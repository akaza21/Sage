use sage_core::sync::lock;
use sage_core::time::now_millis;
use sage_workbench_store::{
    SubthreadState, SubthreadTransition, WaitReason, WakeMode, chat_turn_snapshot,
    flush_last_progress_at, list_delegated_subthreads,
};
use tokio::time::Instant;

use super::runner::DelegationNotice;
use super::supervisor_handle::{DelegationHandle, DelegationSupervisor};
use super::supervisor_queue::FollowUp;
use super::wake::{DeliveryOutcome, execute_parent_delivery};
use super::watchdog::WatchdogActionKind;

impl DelegationHandle {
    fn waits_for_tool(&self, project_id: &str, chat_id: &str) -> Option<bool> {
        let snap = chat_turn_snapshot(&self.database, project_id, chat_id).ok()?;
        Some(snap.latest_turn_state.as_deref() == Some("waitingTool"))
    }

    pub(super) fn on_parent_turn(&self, project_id: &str, parent_chat_id: &str) {
        let ended = chat_turn_snapshot(&self.database, project_id, parent_chat_id)
            .ok()
            .and_then(|snap| snap.latest_turn_state)
            .is_some_and(|state| {
                matches!(
                    state.as_str(),
                    "completed" | "interrupted" | "cancelled" | "failed" | "deliveryUnknown"
                )
            });
        if ended {
            self.deliver_to_parent(project_id, parent_chat_id);
            self.notify_parent_ui_change(project_id, parent_chat_id);
        }
    }

    pub(super) fn deliver_parent_wake(&self, project_id: &str, parent_chat_id: &str) {
        if matches!(
            self.deliver_to_parent(project_id, parent_chat_id),
            Some(
                DeliveryOutcome::StartedTurn { .. }
                    | DeliveryOutcome::Steered { .. }
                    | DeliveryOutcome::Capped { .. }
            )
        ) {
            self.notify_parent_ui_change(project_id, parent_chat_id);
        }
    }

    fn deliver_to_parent(&self, project_id: &str, parent_chat_id: &str) -> Option<DeliveryOutcome> {
        let runner = self.runner()?;
        execute_parent_delivery(&self.database, runner.as_ref(), project_id, parent_chat_id).ok()
    }

    pub(super) fn set_stalled(&self, child_chat_id: &str, stalled: bool) {
        let mut guard = lock(&self.stalled);
        if stalled {
            guard.insert(child_chat_id.to_owned());
        } else {
            guard.remove(child_chat_id);
        }
    }

    pub(super) fn notify_waiters(&self, parent_chat_id: &str) {
        if let Some(notify) = lock(&self.waiters).get(parent_chat_id) {
            notify.notify_waiters();
        }
    }

    pub(super) fn tell_parent(&self, project_id: &str, parent_chat_id: &str) {
        self.notify_waiters(parent_chat_id);
        let active =
            list_delegated_subthreads(&self.database, project_id, Some(parent_chat_id), true);
        if active.is_ok_and(|active| active.is_empty()) {
            lock(&self.waiters).remove(parent_chat_id);
        }
        self.notify_parent_ui_change(project_id, parent_chat_id);
    }

    pub fn notify_parent_ui_change(&self, project_id: &str, parent_chat_id: &str) {
        let sink = lock(&self.notice_sink).clone();
        if let Some(sink) = sink {
            sink(DelegationNotice {
                project_id: project_id.to_owned(),
                parent_chat_id: parent_chat_id.to_owned(),
            });
        }
    }
}

impl DelegationSupervisor {
    /// Hardening H2: tracks progress in memory and writes it at most every 15 s.
    fn record_progress(&mut self, project_id: &str, child_chat_id: &str, waiting_tool: bool) {
        let now = self.handle.now();
        if self
            .watchdog
            .record_progress(project_id, child_chat_id, waiting_tool, now)
        {
            let database = &self.handle.database;
            let _ = flush_last_progress_at(database, project_id, child_chat_id, now_millis());
        }
        self.handle.set_stalled(child_chat_id, false);
    }

    pub(super) fn on_child_progress(&mut self, project_id: &str, child_chat_id: &str) {
        if let Some(waiting_tool) = self.handle.waits_for_tool(project_id, child_chat_id) {
            self.record_progress(project_id, child_chat_id, waiting_tool);
        }
    }

    pub(super) fn reconcile_child(&mut self, project_id: &str, child_chat_id: &str) {
        let Some(child) = self.handle.child(project_id, child_chat_id) else {
            return;
        };
        let Ok(snap) = chat_turn_snapshot(&self.handle.database, project_id, child_chat_id) else {
            return;
        };
        let turn_state = snap.latest_turn_state.as_deref();
        let (state, reason, waits_for) = match turn_state {
            _ if snap.has_pending_approval => {
                (SubthreadState::Waiting, None, Some(WaitReason::Approval))
            }
            Some("waitingUser") => (SubthreadState::Waiting, None, Some(WaitReason::Input)),
            Some(
                "queued" | "sending" | "running" | "waitingModel" | "waitingTool"
                | "waitingApproval" | "cancelling",
            ) => (SubthreadState::Running, None, None),
            Some("completed") => (SubthreadState::Completed, None, None),
            Some("failed" | "interrupted" | "deliveryUnknown") => {
                let reason = snap.latest_terminal_reason.as_deref().unwrap_or("other");
                (SubthreadState::Failed, Some(reason), None)
            }
            Some("cancelled") => (SubthreadState::Cancelled, Some("cancelledByUser"), None),
            _ => return,
        };
        let waiting_tool = turn_state == Some("waitingTool");
        if state == SubthreadState::Running && child.state == SubthreadState::Running {
            self.record_progress(project_id, child_chat_id, waiting_tool);
            self.handle.track_active_child(child_chat_id);
            return;
        }
        if state == child.state && waits_for == child.wait_reason {
            return;
        }
        let from = [
            SubthreadState::Queued,
            SubthreadState::Starting,
            SubthreadState::Waiting,
            SubthreadState::Running,
        ];
        let from = if state == SubthreadState::Running {
            &from[..3]
        } else {
            &from
        };
        let settled = state.is_settled();
        let needs_parent = settled || waits_for == Some(WaitReason::Input);
        let transition = SubthreadTransition::new(from, state)
            .because(reason)
            .waiting_for(waits_for)
            .settling(needs_parent);
        if self
            .handle
            .move_child(project_id, child_chat_id, transition)
            .is_none()
        {
            return;
        }
        self.handle.set_stalled(child_chat_id, false);
        let parent_chat_id = &child.parent_chat_id;
        if state == SubthreadState::Running {
            let now = self.handle.now();
            self.watchdog
                .track_running(project_id, child_chat_id, waiting_tool, now);
            self.handle.track_active_child(child_chat_id);
            return;
        }
        if settled {
            self.watchdog.remove(child_chat_id);
        } else {
            self.watchdog.pause_waiting(child_chat_id);
        }
        let follow_up = if state == SubthreadState::Completed {
            self.start_follow_up(project_id, &child)
        } else {
            FollowUp::None
        };
        if follow_up == FollowUp::Started {
            self.handle
                .notify_parent_ui_change(project_id, parent_chat_id);
            return;
        }
        if settled {
            self.handle.untrack_active_child(child_chat_id);
            if state != SubthreadState::Completed {
                self.handle.clear_queued_prompts(project_id, child_chat_id);
            }
            self.handle.tell_parent(project_id, parent_chat_id);
        } else {
            self.handle.notify_waiters(parent_chat_id);
            self.handle
                .notify_parent_ui_change(project_id, parent_chat_id);
        }
        if follow_up == FollowUp::Failed || needs_parent && child.wake_mode == WakeMode::Always {
            self.schedule_parent_wake(project_id, parent_chat_id);
        }
    }

    pub(super) fn poll_watchdog(&mut self, now: Instant) {
        let handle = self.handle.clone();
        let expired = self
            .watchdog
            .poll_expired_with_state(now, |project_id, child_id| {
                handle.waits_for_tool(project_id, child_id)
            });
        for action in expired {
            let (project_id, child_id) = (&action.project_id, &action.child_chat_id);
            match action.kind {
                WatchdogActionKind::MarkStalled => {
                    handle.set_stalled(child_id, true);
                    if let Some(child) = handle.child(project_id, child_id) {
                        handle.notify_parent_ui_change(project_id, &child.parent_chat_id);
                    }
                }
                WatchdogActionKind::Timeout => {
                    self.stop_child(project_id, child_id);
                    let timed_out = SubthreadTransition::new(
                        &[SubthreadState::Starting, SubthreadState::Running],
                        SubthreadState::TimedOut,
                    )
                    .because(Some("timeout"))
                    .settling(true);
                    if let Some(parent) = handle.move_child(project_id, child_id, timed_out) {
                        handle.tell_parent(project_id, &parent);
                        self.schedule_parent_wake(project_id, &parent);
                    }
                }
            }
        }
    }
}
