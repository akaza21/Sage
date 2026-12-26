use sage_acp_protocol::lifecycle::TurnState;
use sage_core::time::now_millis;
use sage_workbench_store::{
    ChatTurnSnapshot, SubthreadState, SubthreadTransition, WaitReason, WakeMode,
    chat_turn_snapshot, flush_last_progress_at,
};
use tokio::time::Instant;

use super::supervisor_handle::{DelegationHandle, DelegationSupervisor};
use super::supervisor_queue::FollowUp;
use super::wake::{DeliveryOutcome, execute_parent_delivery};
use super::watchdog::Overdue;

pub(super) fn latest_turn(snapshot: &ChatTurnSnapshot) -> Option<TurnState> {
    TurnState::parse(snapshot.latest_turn_state.as_deref()?)
}

impl DelegationHandle {
    fn waits_for_tool(&self, project: &str, chat: &str) -> Option<bool> {
        let snapshot = chat_turn_snapshot(&self.database, project, chat).ok()?;
        Some(latest_turn(&snapshot) == Some(TurnState::WaitingTool))
    }

    pub(super) fn on_parent_turn(&self, project: &str, parent: &str) {
        let ended = chat_turn_snapshot(&self.database, project, parent)
            .ok()
            .and_then(|snapshot| latest_turn(&snapshot))
            .is_some_and(TurnState::is_terminal);
        if ended {
            self.deliver_to_parent(project, parent);
            self.refresh_parent(project, parent);
        }
    }

    pub(super) fn deliver_parent_wake(&self, project: &str, parent: &str) {
        if matches!(
            self.deliver_to_parent(project, parent),
            Some(DeliveryOutcome::StartedTurn | DeliveryOutcome::Steered | DeliveryOutcome::Capped)
        ) {
            self.refresh_parent(project, parent);
        }
    }

    fn deliver_to_parent(&self, project: &str, parent: &str) -> Option<DeliveryOutcome> {
        let runner = self.runner()?;
        execute_parent_delivery(&self.database, runner.as_ref(), project, parent).ok()
    }
}

impl DelegationSupervisor {
    /// Hardening H2: tracks progress in memory and writes it at most every 15 s.
    fn record_progress(&mut self, project: &str, child: &str, waiting_tool: bool) {
        let now = self.handle.now();
        if self
            .watchdog
            .record_progress(project, child, waiting_tool, now)
        {
            let _ = flush_last_progress_at(&self.handle.database, project, child, now_millis());
        }
        self.handle.set_stalled(child, false);
    }

    pub(super) fn on_child_progress(&mut self, project: &str, child: &str) {
        if let Some(waiting_tool) = self.handle.waits_for_tool(project, child) {
            self.record_progress(project, child, waiting_tool);
        }
    }

    pub(super) fn reconcile_child(&mut self, project: &str, child_id: &str) {
        let Some(child) = self.handle.child(project, child_id) else {
            return;
        };
        let Ok(snapshot) = chat_turn_snapshot(&self.handle.database, project, child_id) else {
            return;
        };
        let turn = latest_turn(&snapshot);
        let (state, reason, waits_for) = match turn {
            _ if snapshot.has_pending_approval => {
                (SubthreadState::Waiting, None, Some(WaitReason::Approval))
            }
            None => return,
            Some(TurnState::WaitingUser) => {
                (SubthreadState::Waiting, None, Some(WaitReason::Input))
            }
            Some(TurnState::Completed) => (SubthreadState::Completed, None, None),
            Some(TurnState::Cancelled) => {
                (SubthreadState::Cancelled, Some("cancelledByUser"), None)
            }
            Some(turn) if turn.is_terminal() => {
                let reason = snapshot.latest_terminal_reason.as_deref();
                (SubthreadState::Failed, reason.or(Some("other")), None)
            }
            Some(_) => (SubthreadState::Running, None, None),
        };
        let running = state == SubthreadState::Running;
        let waiting_tool = turn == Some(TurnState::WaitingTool);
        if running && child.state == SubthreadState::Running {
            self.record_progress(project, child_id, waiting_tool);
            self.handle.set_running(child_id);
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
        let settled = state.is_settled();
        let needs_parent = settled || waits_for == Some(WaitReason::Input);
        let transition = SubthreadTransition::new(&from[..if running { 3 } else { 4 }], state)
            .because(reason)
            .waiting_for(waits_for)
            .settling(needs_parent);
        if self
            .handle
            .move_child(project, child_id, transition)
            .is_none()
        {
            return;
        }
        if running {
            self.track_running(project, child_id, waiting_tool);
            return;
        }
        self.handle.set_stalled(child_id, false);
        if settled {
            self.watchdog.remove(child_id);
        } else {
            self.watchdog.pause_waiting(child_id);
        }
        let follow_up = match state {
            SubthreadState::Completed => self.start_follow_up(&child),
            _ => FollowUp::None,
        };
        let parent = &child.parent_chat_id;
        if follow_up == FollowUp::Started {
            self.handle.refresh_parent(project, parent);
            return;
        }
        if settled {
            self.handle.set_ended(child_id);
            if state != SubthreadState::Completed {
                self.handle.clear_queued_prompts(project, child_id);
            }
        }
        self.handle.tell_parent(project, parent);
        if follow_up == FollowUp::Failed || needs_parent && child.wake_mode == WakeMode::Always {
            self.schedule_parent_wake(project, parent);
        }
    }

    pub(super) fn poll_watchdog(&mut self, now: Instant) {
        let handle = self.handle.clone();
        let waits_for_tool = |project: &str, child: &str| handle.waits_for_tool(project, child);
        while let Some((project, child, overdue)) = self.watchdog.next_overdue(now, waits_for_tool)
        {
            if overdue == Overdue::Stalled {
                handle.set_stalled(&child, true);
                if let Some(child) = handle.child(&project, &child) {
                    handle.refresh_parent(&project, &child.parent_chat_id);
                }
                continue;
            }
            self.stop_child(&project, &child);
            let timed_out = SubthreadTransition::new(
                &[SubthreadState::Starting, SubthreadState::Running],
                SubthreadState::TimedOut,
            )
            .because(Some("timeout"))
            .settling(true);
            if let Some(parent) = handle.move_child(&project, &child, timed_out) {
                handle.tell_parent(&project, &parent);
                self.schedule_parent_wake(&project, &parent);
            }
        }
    }
}
