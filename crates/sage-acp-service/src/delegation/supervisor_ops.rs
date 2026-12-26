use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_workbench_store::{
    DelegatedSubthreadSummary, SubthreadState, SubthreadTransition, WaitReason, WakeMode,
    cancel_descendants_in_store, cancel_subthread_cascade, get_delegated_subthread, move_subthread,
};

use super::runner::{
    ChildOwnerRef, ChildSteerRequest, ChildTurnRequest, DispatchMode, DispatchReceipt, RunnerError,
    find_harness,
};
use super::spawn_approval::approve_spawn_in_store;
use super::supervisor_handle::{DelegationHandle, DelegationSupervisor};
use super::wire::{DelegationError, DelegationErrorCode};

pub(super) fn stored_access(raw: &str) -> SessionAccessMode {
    SessionAccessMode::parse(raw).unwrap_or(SessionAccessMode::ReadOnly)
}

pub(super) fn child_turn(
    project_id: &str,
    child: &DelegatedSubthreadSummary,
    prompt: String,
    client_intent_id: String,
) -> ChildTurnRequest {
    ChildTurnRequest {
        project_id: project_id.to_owned(),
        chat_id: child.child_chat_id.clone(),
        binding_id: child.binding_id.clone(),
        model_id: child.model_id.clone(),
        effort: child.requested_effort.clone(),
        access_mode: Some(stored_access(&child.access_mode)),
        prompt,
        client_intent_id,
    }
}

impl DelegationHandle {
    pub(super) fn child(
        &self,
        project_id: &str,
        child_chat_id: &str,
    ) -> Option<DelegatedSubthreadSummary> {
        get_delegated_subthread(&self.database, project_id, child_chat_id)
            .ok()
            .flatten()
    }

    pub(super) fn move_child(
        &self,
        project_id: &str,
        child_chat_id: &str,
        transition: SubthreadTransition<'_>,
    ) -> Option<String> {
        move_subthread(&self.database, project_id, child_chat_id, transition)
            .ok()
            .flatten()
    }

    pub(super) fn claim_child(
        &self,
        project_id: &str,
        child_chat_id: &str,
        from: SubthreadState,
    ) -> bool {
        let starting =
            SubthreadTransition::new(std::slice::from_ref(&from), SubthreadState::Starting);
        self.move_child(project_id, child_chat_id, starting)
            .is_some()
    }

    pub(super) fn fail_child(
        &self,
        project_id: &str,
        child_chat_id: &str,
        from: SubthreadState,
    ) -> bool {
        self.clear_queued_prompts(project_id, child_chat_id);
        let failed = SubthreadTransition::new(std::slice::from_ref(&from), SubthreadState::Failed)
            .because(Some("harnessExited"))
            .settling(true);
        self.move_child(project_id, child_chat_id, failed).is_some()
    }
}

impl DelegationSupervisor {
    pub(super) fn track_started(&mut self, project_id: &str, child_chat_id: &str) {
        let now = self.handle.now();
        self.watchdog
            .track_running(project_id, child_chat_id, false, now);
        self.handle.track_active_child(child_chat_id);
    }

    pub(super) fn stop_child(&mut self, project_id: &str, child_chat_id: &str) {
        if let Some(runner) = self.handle.runner() {
            let _ = runner.cancel(ChildOwnerRef {
                project_id: project_id.to_owned(),
                chat_id: child_chat_id.to_owned(),
            });
        }
        self.watchdog.remove(child_chat_id);
        self.handle.clear_queued_prompts(project_id, child_chat_id);
        self.handle.set_stalled(child_chat_id, false);
        self.handle.untrack_active_child(child_chat_id);
    }

    /// N8: claims the queued row (Queued -> Starting, clearing initial_prompt) before the
    /// runner starts, with a deterministic intent id, so a second dispatch never starts a
    /// duplicate first turn.
    pub(super) fn dispatch_queued(
        &mut self,
        project_id: &str,
        child_chat_id: &str,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        let handle = &self.handle;
        let Some(runner) = handle.runner() else {
            return;
        };
        let Some(child) = handle.child(project_id, child_chat_id) else {
            return;
        };
        if child.state != SubthreadState::Queued
            || child.wait_reason.is_some()
            || !handle.claim_child(project_id, child_chat_id, SubthreadState::Queued)
        {
            return;
        }
        let request = ChildTurnRequest {
            access_mode: Some(access_mode),
            ..child_turn(project_id, &child, prompt, format!("spawn-{child_chat_id}"))
        };
        if runner.start_turn(request).is_ok() {
            self.track_started(project_id, child_chat_id);
        } else if !handle.fail_child(project_id, child_chat_id, SubthreadState::Starting) {
            return;
        } else if child.wake_mode == WakeMode::Always {
            handle.notify_waiters(&child.parent_chat_id);
            self.schedule_parent_wake(project_id, &child.parent_chat_id);
        }
        self.handle
            .notify_parent_ui_change(project_id, &child.parent_chat_id);
    }

    pub(super) fn send_message(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        child_chat_id: &str,
        prompt: String,
        delivery: &str,
    ) -> Result<DispatchReceipt, DelegationError> {
        let child = get_delegated_subthread(&self.handle.database, project_id, child_chat_id)
            .map_err(DelegationError::store_read)?
            .filter(|child| child.parent_chat_id == parent_chat_id)
            .ok_or_else(DelegationError::not_found)?;
        if child.state == SubthreadState::Orphaned {
            return Err(DelegationError::new(
                DelegationErrorCode::Terminal,
                "Cannot send to an orphaned sub-agent.",
            ));
        }
        let runner = self
            .handle
            .runner()
            .ok_or_else(|| DelegationError::internal("Child runner unavailable"))?;
        let receipt_id = format!("rcpt-{}", uuid::Uuid::new_v4());
        let turn = child_turn(project_id, &child, prompt.clone(), receipt_id.clone());
        let steer = ChildSteerRequest {
            project_id: project_id.to_owned(),
            chat_id: child_chat_id.to_owned(),
            prompt,
            client_message_id: receipt_id,
        };
        let settled = child.state.is_settled();
        let waiting = child.state == SubthreadState::Waiting;
        let idle = settled || waiting && child.wait_reason == Some(WaitReason::Input);
        let can_steer = || {
            find_harness(&runner.admitted_harnesses(), child.binding_id.as_deref())
                .is_some_and(|harness| harness.active_turn_steer)
        };
        let result = match delivery {
            "steer" => runner.steer(steer),
            "queue" | "auto" if idle => runner.start_turn(turn),
            "auto" if can_steer() => runner.steer(steer).or_else(|_| runner.enqueue(turn)),
            "queue" | "auto" => runner.enqueue(turn),
            other => return Err(DelegationError::unknown("delivery mode", other)),
        };
        let receipt = result.map_err(runner_refusal)?;
        if receipt.mode == DispatchMode::StartedTurn
            && (settled || waiting && child.wait_reason != Some(WaitReason::Approval))
        {
            let from = [
                SubthreadState::Waiting,
                SubthreadState::Completed,
                SubthreadState::Failed,
                SubthreadState::Cancelled,
                SubthreadState::TimedOut,
            ];
            let running = SubthreadTransition::new(&from, SubthreadState::Running);
            self.handle.move_child(project_id, child_chat_id, running);
            self.track_started(project_id, child_chat_id);
            self.handle
                .notify_parent_ui_change(project_id, parent_chat_id);
        }
        Ok(receipt)
    }

    pub(super) fn cancel_subthread(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        child_chat_id: &str,
        cascade: bool,
        reason: &str,
        notify_parent: bool,
    ) -> Result<(bool, Vec<String>), DelegationError> {
        let outcome = cancel_subthread_cascade(
            &self.handle.database,
            project_id,
            parent_chat_id,
            child_chat_id,
            reason,
            cascade,
            notify_parent,
        )
        .map_err(|_| DelegationError::internal("Cancel failed"))?
        .ok_or_else(DelegationError::not_found)?;
        self.finish_cancelled(project_id, parent_chat_id, &outcome.cancelled_ids);
        if notify_parent && !outcome.cancelled_ids.is_empty() {
            self.schedule_parent_wake(project_id, parent_chat_id);
        }
        Ok((outcome.already_settled, outcome.cancelled_ids))
    }

    pub(super) fn cancel_descendants(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        reason: &str,
    ) -> Vec<String> {
        let cancelled =
            cancel_descendants_in_store(&self.handle.database, project_id, parent_chat_id, reason)
                .unwrap_or_default();
        self.finish_cancelled(project_id, parent_chat_id, &cancelled);
        cancelled
    }

    fn finish_cancelled(&mut self, project_id: &str, parent_chat_id: &str, ids: &[String]) {
        for id in ids {
            self.stop_child(project_id, id);
        }
        if !ids.is_empty() {
            self.handle.tell_parent(project_id, parent_chat_id);
        }
    }

    pub(super) fn approve_spawn(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        child_chat_id: &str,
        allow_for_chat: bool,
    ) -> Result<bool, DelegationError> {
        let approved = approve_spawn_in_store(
            &self.handle.database,
            &self.handle.spawn_approval,
            project_id,
            parent_chat_id,
            child_chat_id,
            allow_for_chat,
        )?;
        if approved {
            self.resync_non_settled();
            self.handle
                .notify_parent_ui_change(project_id, parent_chat_id);
        }
        Ok(approved)
    }
}

fn runner_refusal(error: RunnerError) -> DelegationError {
    let code = match error {
        RunnerError::QueueFull => DelegationErrorCode::QueueFull,
        RunnerError::CapLiveTrees => DelegationErrorCode::CapLiveTrees,
        RunnerError::SteerUnsupported | RunnerError::Busy => DelegationErrorCode::Internal,
        RunnerError::LaunchFailed(_) | RunnerError::Unavailable(_) => {
            return DelegationError::internal("Sub-agent dispatch failed.");
        }
    };
    DelegationError::new(code, error.to_string())
}
