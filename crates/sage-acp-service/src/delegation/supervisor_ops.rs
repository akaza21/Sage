use std::sync::Arc;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_workbench_store::{
    SubthreadState, TransitionRequest, WaitReason, WakeMode, cancel_descendants_in_store,
    cancel_subthread_cascade, get_delegated_subthread, transition_subthread_state,
};
use tokio::time::Instant;

use super::runner::{
    ChildOwnerRef, ChildRunner, ChildSteerRequest, ChildTurnRequest, DispatchMode, DispatchReceipt,
    RunnerError,
};
use super::supervisor_handle::{DelegationHandle, SupervisorCmd};
use super::supervisor_turn::notify_parent_ui;
use super::watchdog::WatchdogTracker;
use super::wire::{DelegationError, DelegationErrorCode};

pub(super) struct DispatchOutcome {
    pub parent_chat_id: String,
    pub started: bool,
    pub failed_and_wake: bool,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal supervisor dispatch helper with explicit clock instant"
)]
pub(super) fn dispatch_queued_child(
    database: &Database,
    runner: &dyn ChildRunner,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    prompt: String,
    access_mode: SessionAccessMode,
    now: Instant,
) -> Option<DispatchOutcome> {
    let summary = get_delegated_subthread(database, project_id, child_chat_id)
        .ok()
        .flatten()?;
    if summary.state != SubthreadState::Queued || summary.wait_reason.is_some() {
        return None;
    }
    // N8: claim the queued row atomically (Queued -> Starting, clearing initial_prompt)
    // before invoking the runner, and use a deterministic intent id so re-dispatch
    // can never start a duplicate first turn.
    let claimed = transition_subthread_state(
        database,
        TransitionRequest {
            project_id,
            child_chat_id,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Starting,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: false,
            progress_at_ms: Some(now_millis()),
        },
    )
    .ok()
    .is_some_and(|out| out.applied);
    if !claimed {
        return None;
    }
    let req = ChildTurnRequest {
        project_id: project_id.to_owned(),
        chat_id: child_chat_id.to_owned(),
        binding_id: summary.binding_id,
        model_id: summary.model_id,
        effort: summary.requested_effort,
        access_mode: Some(access_mode),
        prompt,
        client_intent_id: format!("spawn-{child_chat_id}"),
    };
    match runner.start_turn(req) {
        Ok(_) => {
            watchdog.track_running(project_id, child_chat_id, false, now);
            Some(DispatchOutcome {
                parent_chat_id: summary.parent_chat_id,
                started: true,
                failed_and_wake: false,
            })
        }
        Err(_) => {
            super::supervisor_queue::clear_child_queued_prompts(
                database,
                project_id,
                child_chat_id,
            );
            let applied = transition_subthread_state(
                database,
                TransitionRequest {
                    project_id,
                    child_chat_id,
                    allowed_from: &[SubthreadState::Starting],
                    to_state: SubthreadState::Failed,
                    state_reason: Some("harnessExited"),
                    wait_reason: None,
                    increment_settle_generation: true,
                    progress_at_ms: Some(now_millis()),
                },
            )
            .ok()
            .is_some_and(|out| out.applied);
            applied.then_some(DispatchOutcome {
                parent_chat_id: summary.parent_chat_id,
                started: false,
                failed_and_wake: summary.wake_mode == WakeMode::Always,
            })
        }
    }
}

pub(super) struct SendMessageOp<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub child_chat_id: &'a str,
    pub prompt: String,
    pub delivery: &'a str,
    pub now: Instant,
}

pub(super) fn send_child_message(
    database: &Database,
    runner: Option<Arc<dyn ChildRunner>>,
    watchdog: &mut WatchdogTracker,
    op: SendMessageOp<'_>,
) -> Result<(DispatchReceipt, bool), DelegationError> {
    let SendMessageOp {
        project_id,
        parent_chat_id,
        child_chat_id,
        prompt,
        delivery,
        now,
    } = op;
    let summary = get_delegated_subthread(database, project_id, child_chat_id)
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?
        .filter(|s| s.parent_chat_id == parent_chat_id)
        .ok_or_else(|| {
            DelegationError::new(DelegationErrorCode::NotFound, "Sub-agent not found")
        })?;
    if summary.state == SubthreadState::Orphaned {
        return Err(DelegationError::new(
            DelegationErrorCode::Terminal,
            "Cannot send to an orphaned sub-agent.",
        ));
    }
    let runner = runner.ok_or_else(|| {
        DelegationError::new(DelegationErrorCode::Internal, "Child runner unavailable")
    })?;
    let access_mode =
        super::parse_access_mode(&summary.access_mode).unwrap_or(SessionAccessMode::ReadOnly);
    let receipt_id = format!("rcpt-{}", uuid::Uuid::new_v4());
    let turn_req = ChildTurnRequest {
        project_id: project_id.to_owned(),
        chat_id: child_chat_id.to_owned(),
        binding_id: summary.binding_id.clone(),
        model_id: summary.model_id.clone(),
        effort: summary.requested_effort.clone(),
        access_mode: Some(access_mode),
        prompt: prompt.clone(),
        client_intent_id: receipt_id.clone(),
    };
    let idle_for_new_turn = summary.state.is_settled()
        || (summary.state == SubthreadState::Waiting
            && summary.wait_reason == Some(WaitReason::Input));
    let result = match delivery {
        "queue" => {
            if idle_for_new_turn {
                runner.start_turn(turn_req)
            } else {
                runner.enqueue(turn_req)
            }
        }
        "steer" => runner.steer(ChildSteerRequest {
            project_id: project_id.to_owned(),
            chat_id: child_chat_id.to_owned(),
            prompt,
            client_message_id: receipt_id,
        }),
        "auto" => {
            if idle_for_new_turn {
                runner.start_turn(turn_req)
            } else {
                let harnesses = runner.admitted_harnesses();
                let can_steer = summary
                    .binding_id
                    .as_deref()
                    .and_then(|id| harnesses.iter().find(|h| h.harness_id == id))
                    .is_some_and(|h| h.active_turn_steer);
                if can_steer {
                    runner
                        .steer(ChildSteerRequest {
                            project_id: project_id.to_owned(),
                            chat_id: child_chat_id.to_owned(),
                            prompt,
                            client_message_id: receipt_id,
                        })
                        .or_else(|_| runner.enqueue(turn_req))
                } else {
                    runner.enqueue(turn_req)
                }
            }
        }
        other => {
            return Err(DelegationError::invalid_arguments(format!(
                "Invalid delivery mode '{other}'"
            )));
        }
    };
    let receipt = result.map_err(map_runner_error)?;
    let transitioned = receipt.mode == DispatchMode::StartedTurn
        && (summary.state.is_settled()
            || (summary.state == SubthreadState::Waiting
                && summary.wait_reason != Some(WaitReason::Approval)));
    if transitioned {
        let _ = transition_subthread_state(
            database,
            TransitionRequest {
                project_id,
                child_chat_id,
                allowed_from: &[
                    SubthreadState::Waiting,
                    SubthreadState::Completed,
                    SubthreadState::Failed,
                    SubthreadState::Cancelled,
                    SubthreadState::TimedOut,
                ],
                to_state: SubthreadState::Running,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: false,
                progress_at_ms: Some(now_millis()),
            },
        );
        watchdog.track_running(project_id, child_chat_id, false, now);
    }
    Ok((receipt, transitioned))
}

pub(super) struct CancelSubthreadOp<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub child_chat_id: &'a str,
    pub cascade: bool,
    pub reason: &'a str,
    pub notify_parent: bool,
}

pub(super) fn cancel_child_subthread(
    database: &Database,
    runner: Option<Arc<dyn ChildRunner>>,
    watchdog: &mut WatchdogTracker,
    op: CancelSubthreadOp<'_>,
) -> Result<(bool, Vec<String>), DelegationError> {
    let CancelSubthreadOp {
        project_id,
        parent_chat_id,
        child_chat_id,
        cascade,
        reason,
        notify_parent,
    } = op;
    let Some(outcome) = cancel_subthread_cascade(
        database,
        project_id,
        parent_chat_id,
        child_chat_id,
        reason,
        cascade,
        notify_parent,
    )
    .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Cancel failed"))?
    else {
        return Err(DelegationError::new(
            DelegationErrorCode::NotFound,
            "Sub-agent not found",
        ));
    };
    for id in &outcome.cancelled_ids {
        if let Some(ref r) = runner {
            let _ = r.cancel(ChildOwnerRef {
                project_id: project_id.to_owned(),
                chat_id: id.clone(),
            });
        }
        watchdog.remove(id);
    }
    Ok((outcome.already_settled, outcome.cancelled_ids))
}

pub(super) fn cancel_parent_descendants(
    database: &Database,
    runner: Option<Arc<dyn ChildRunner>>,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    parent_chat_id: &str,
    reason: &str,
) -> Vec<String> {
    let cancelled = cancel_descendants_in_store(database, project_id, parent_chat_id, reason)
        .unwrap_or_default();
    for id in &cancelled {
        if let Some(ref r) = runner {
            let _ = r.cancel(ChildOwnerRef {
                project_id: project_id.to_owned(),
                chat_id: id.clone(),
            });
        }
        watchdog.remove(id);
    }
    cancelled
}

fn map_runner_error(error: RunnerError) -> DelegationError {
    match error {
        RunnerError::QueueFull => {
            DelegationError::new(DelegationErrorCode::QueueFull, error.to_string())
        }
        RunnerError::CapLiveTrees => {
            DelegationError::new(DelegationErrorCode::CapLiveTrees, error.to_string())
        }
        RunnerError::SteerUnsupported | RunnerError::Busy => {
            DelegationError::new(DelegationErrorCode::Internal, error.to_string())
        }
        RunnerError::LaunchFailed(_) | RunnerError::Unavailable(_) => {
            DelegationError::new(DelegationErrorCode::Internal, "Sub-agent dispatch failed.")
        }
    }
}

impl DelegationHandle {
    pub fn set_spawn_approval_required(&self, required: bool) {
        self.spawn_approval.set_required(required);
    }

    pub fn notify_parent_ui_change(&self, project_id: &str, parent_chat_id: &str) {
        notify_parent_ui(self, project_id, parent_chat_id);
    }

    pub async fn approve_spawn(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) -> Result<bool, DelegationError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(SupervisorCmd::ApproveSpawn {
                project_id,
                parent_chat_id,
                child_chat_id,
                allow_for_chat,
                reply: tx,
            })
            .await
            .map_err(|_| {
                DelegationError::new(
                    DelegationErrorCode::Internal,
                    "Delegation supervisor unavailable",
                )
            })?;
        rx.await.map_err(|_| {
            DelegationError::new(
                DelegationErrorCode::Internal,
                "Delegation supervisor dropped reply",
            )
        })?
    }

    pub async fn decline_spawn(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) -> Result<bool, DelegationError> {
        let (_, cancelled) = self
            .cancel_subthread(
                project_id,
                parent_chat_id,
                child_chat_id,
                false,
                "spawnDeclined".into(),
                true,
            )
            .await?;
        Ok(!cancelled.is_empty())
    }

    pub async fn reconcile_missing_bindings(
        &self,
        missing_bindings: std::collections::HashSet<String>,
    ) -> Option<Vec<String>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(SupervisorCmd::ReconcileMissingBindings {
                missing_bindings,
                reply: tx,
            })
            .await
            .ok()?;
        rx.await.ok()
    }
}
