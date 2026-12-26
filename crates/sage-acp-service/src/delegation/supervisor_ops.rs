use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_workbench_store::{
    DelegatedSubthreadSummary, SubthreadState, SubthreadTransition, WaitReason, WakeMode,
    get_delegated_subthread, move_subthread,
};

use super::runner::{
    ChildOwnerRef, ChildSteerRequest, ChildTurnRequest, DispatchMode, DispatchReceipt, RunnerError,
    find_harness,
};
use super::supervisor_handle::{DelegationHandle, DelegationSupervisor};
use super::wire::{DelegationError, DelegationErrorCode};
use crate::chat_queue::ChatQueueStore as _;

pub(super) fn stored_access(raw: &str) -> SessionAccessMode {
    SessionAccessMode::parse(raw).unwrap_or(SessionAccessMode::ReadOnly)
}

pub(super) fn child_turn(
    child: &DelegatedSubthreadSummary,
    prompt: String,
    client_intent_id: String,
) -> ChildTurnRequest {
    ChildTurnRequest {
        project_id: child.project_id.clone(),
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
    pub(super) fn child(&self, project: &str, child: &str) -> Option<DelegatedSubthreadSummary> {
        get_delegated_subthread(&self.database, project, child)
            .ok()
            .flatten()
    }

    pub(super) fn move_child(
        &self,
        project: &str,
        child: &str,
        transition: SubthreadTransition<'_>,
    ) -> Option<String> {
        move_subthread(&self.database, project, child, transition)
            .ok()
            .flatten()
    }

    pub(super) fn claim_child(&self, project: &str, child: &str, from: SubthreadState) -> bool {
        let from = [from];
        let starting = SubthreadTransition::new(&from, SubthreadState::Starting);
        self.move_child(project, child, starting).is_some()
    }

    pub(super) fn fail_child(&self, project: &str, child: &str, from: SubthreadState) -> bool {
        self.clear_queued_prompts(project, child);
        let from = [from];
        let failed = SubthreadTransition::new(&from, SubthreadState::Failed)
            .because(Some("harnessExited"))
            .settling(true);
        self.move_child(project, child, failed).is_some()
    }

    /// Clears any pending durable follow-up prompts on a cancelled/failed child so archive is never blocked.
    pub(super) fn clear_queued_prompts(&self, project: &str, child: &str) {
        let _ = self
            .database
            .replace_chat_queued_prompts(project, child, &[]);
    }

    pub async fn send_message(
        &self,
        project: String,
        parent: String,
        child: String,
        prompt: String,
        delivery: String,
    ) -> Result<DispatchReceipt, DelegationError> {
        self.ask(move |supervisor| {
            let child = get_delegated_subthread(&supervisor.handle.database, &project, &child)?
                .filter(|child| child.parent_chat_id == parent)
                .ok_or_else(DelegationError::not_found)?;
            supervisor.send_message(&child, prompt, &delivery)
        })
        .await?
    }
}

impl DelegationSupervisor {
    pub(super) fn track_running(&mut self, project: &str, child: &str, waiting_tool: bool) {
        let now = self.handle.now();
        self.watchdog
            .record_progress(project, child, waiting_tool, now);
        self.handle.set_running(child);
    }

    pub(super) fn stop_child(&mut self, project: &str, child: &str) {
        if let Some(runner) = self.handle.runner() {
            let _ = runner.cancel(ChildOwnerRef {
                project_id: project.to_owned(),
                chat_id: child.to_owned(),
            });
        }
        self.watchdog.remove(child);
        self.handle.clear_queued_prompts(project, child);
        self.handle.set_ended(child);
    }

    pub(super) fn finish_cancelled(&mut self, project: &str, parent: &str, children: &[String]) {
        for child in children {
            self.stop_child(project, child);
        }
        if !children.is_empty() {
            self.handle.tell_parent(project, parent);
        }
    }

    /// N8: claims the queued row (Queued -> Starting, clearing initial_prompt) before the
    /// runner starts, with a deterministic intent id, so a second dispatch never starts a
    /// duplicate first turn.
    pub(super) fn dispatch_queued(
        &mut self,
        project: &str,
        child_id: &str,
        prompt: String,
        access_mode: SessionAccessMode,
    ) {
        let handle = &self.handle;
        let (Some(runner), Some(child)) = (handle.runner(), handle.child(project, child_id)) else {
            return;
        };
        if child.state != SubthreadState::Queued
            || child.wait_reason.is_some()
            || !handle.claim_child(project, child_id, SubthreadState::Queued)
        {
            return;
        }
        let request = ChildTurnRequest {
            access_mode: Some(access_mode),
            ..child_turn(&child, prompt, format!("spawn-{child_id}"))
        };
        if runner.start_turn(request).is_ok() {
            self.track_running(project, child_id, false);
        } else if !handle.fail_child(project, child_id, SubthreadState::Starting) {
            return;
        } else if child.wake_mode == WakeMode::Always {
            handle.notify_waiters();
            self.schedule_parent_wake(project, &child.parent_chat_id);
        }
        self.handle.refresh_parent(project, &child.parent_chat_id);
    }

    fn send_message(
        &mut self,
        child: &DelegatedSubthreadSummary,
        prompt: String,
        delivery: &str,
    ) -> Result<DispatchReceipt, DelegationError> {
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
        let turn = child_turn(child, prompt.clone(), receipt_id.clone());
        let steer = ChildSteerRequest {
            project_id: child.project_id.clone(),
            chat_id: child.child_chat_id.clone(),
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
            let (project, child_id) = (&child.project_id, &child.child_chat_id);
            let running = SubthreadTransition::new(&from, SubthreadState::Running);
            self.handle.move_child(project, child_id, running);
            self.track_running(project, child_id, false);
            self.handle.refresh_parent(project, &child.parent_chat_id);
        }
        Ok(receipt)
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
