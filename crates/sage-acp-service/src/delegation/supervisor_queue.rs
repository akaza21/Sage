//! FIFO durable prompt queue drain and cleanup for delegated child chats (`Q2`).

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_workbench_store::{
    SubthreadState, TransitionRequest, chat_turn_snapshot, flush_last_progress_at,
    get_delegated_subthread, reconcile_missing_delegation_parent_bindings,
    transition_subthread_state,
};
use tokio::time::Instant;

use crate::chat_queue::ChatQueueStore as _;

use super::runner::{ChildOwnerRef, ChildTurnRequest};
use super::supervisor_handle::DelegationHandle;
use super::watchdog::WatchdogTracker;

pub(super) enum DrainOutcome {
    Empty,
    Dispatched { parent_chat_id: String },
    Failed { parent_chat_id: String },
}

/// Clears any pending durable follow-up prompts on a cancelled/failed child so archive is never blocked.
pub(super) fn clear_child_queued_prompts(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
) {
    let _ = database.replace_chat_queued_prompts(project_id, child_chat_id, &[]);
}

/// Runs the orphan-only missing-parent-binding reconcile, cancelling any active runner turn,
/// clearing durable follow-ups, untracking watchdogs, and notifying affected parents (`RC1`/`RC2`).
pub(super) fn reconcile_missing_bindings_and_notify(
    handle: &DelegationHandle,
    watchdog: &mut WatchdogTracker,
    missing_bindings: &std::collections::HashSet<String>,
) -> Vec<String> {
    let orphaned = reconcile_missing_delegation_parent_bindings(&handle.database, |binding| {
        missing_bindings.contains(binding)
    })
    .unwrap_or_default();
    let runner = handle.runner();
    let mut parents = std::collections::HashSet::new();
    let mut child_ids = Vec::with_capacity(orphaned.len());
    for (project_id, parent_chat_id, child_id) in orphaned {
        if let Some(ref r) = runner {
            let _ = r.cancel(ChildOwnerRef {
                project_id: project_id.clone(),
                chat_id: child_id.clone(),
            });
        }
        clear_child_queued_prompts(&handle.database, &project_id, &child_id);
        watchdog.remove(&child_id);
        super::supervisor_turn::set_stalled(handle, &child_id, false);
        handle.untrack_active_child(&child_id);
        parents.insert((project_id, parent_chat_id));
        child_ids.push(child_id);
    }
    for (project_id, parent_chat_id) in parents {
        super::supervisor_turn::notify_waiters(handle, &parent_chat_id);
        super::supervisor_turn::prune_waiter_if_idle(handle, &project_id, &parent_chat_id);
        super::supervisor_turn::notify_parent_ui(handle, &project_id, &parent_chat_id);
    }
    child_ids
}

pub(super) fn apply_child_progress(
    database: &Database,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    now_instant: Instant,
) -> bool {
    let Ok(snap) = chat_turn_snapshot(database, project_id, child_chat_id) else {
        return false;
    };
    let waiting_tool = snap.latest_turn_state.as_deref() == Some("waitingTool");
    if watchdog.record_progress(project_id, child_chat_id, waiting_tool, now_instant) {
        let _ = flush_last_progress_at(database, project_id, child_chat_id, now_millis());
    }
    true
}

pub(super) fn apply_watchdog_timeout(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
) -> Option<String> {
    clear_child_queued_prompts(database, project_id, child_chat_id);
    let out = transition_subthread_state(
        database,
        TransitionRequest {
            project_id,
            child_chat_id,
            allowed_from: &[SubthreadState::Starting, SubthreadState::Running],
            to_state: SubthreadState::TimedOut,
            state_reason: Some("timeout"),
            wait_reason: None,
            increment_settle_generation: true,
            progress_at_ms: Some(now_millis()),
        },
    )
    .ok()?;
    out.applied.then_some(out.parent_chat_id).flatten()
}

/// Pops the next queued follow-up prompt (FIFO) when a child finishes a turn and dispatches it.
/// Claims `Completed -> Starting` before popping so a lost claim never discards a prompt, and
/// clears remaining queued prompts on failure so archiving the child chat is never blocked (`Q4`).
pub(super) fn drain_next_queued_child_prompt(
    handle: &DelegationHandle,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    now: Instant,
) -> DrainOutcome {
    let has_queued = handle
        .database
        .project_chat_queued_prompts(project_id)
        .ok()
        .and_then(|map| map.get(child_chat_id).map(|v| !v.is_empty()))
        .unwrap_or(false);
    if !has_queued {
        return DrainOutcome::Empty;
    }
    let Some(summary) = get_delegated_subthread(&handle.database, project_id, child_chat_id)
        .ok()
        .flatten()
    else {
        return DrainOutcome::Empty;
    };
    let Some(runner) = handle.runner() else {
        clear_child_queued_prompts(&handle.database, project_id, child_chat_id);
        let _ = transition_subthread_state(
            &handle.database,
            TransitionRequest {
                project_id,
                child_chat_id,
                allowed_from: &[SubthreadState::Completed],
                to_state: SubthreadState::Failed,
                state_reason: Some("harnessExited"),
                wait_reason: None,
                increment_settle_generation: true,
                progress_at_ms: Some(now_millis()),
            },
        );
        return DrainOutcome::Failed {
            parent_chat_id: summary.parent_chat_id,
        };
    };
    let claimed = transition_subthread_state(
        &handle.database,
        TransitionRequest {
            project_id,
            child_chat_id,
            allowed_from: &[SubthreadState::Completed],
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
        return DrainOutcome::Empty;
    }
    let Ok(Some(queued)) = handle
        .database
        .pop_next_chat_queued_prompt(project_id, child_chat_id)
    else {
        let _ = transition_subthread_state(
            &handle.database,
            TransitionRequest {
                project_id,
                child_chat_id,
                allowed_from: &[SubthreadState::Starting],
                to_state: SubthreadState::Completed,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: false,
                progress_at_ms: Some(now_millis()),
            },
        );
        return DrainOutcome::Empty;
    };
    let access_mode =
        super::parse_access_mode(&summary.access_mode).unwrap_or(SessionAccessMode::ReadOnly);
    let req = ChildTurnRequest {
        project_id: project_id.to_owned(),
        chat_id: child_chat_id.to_owned(),
        binding_id: Some(queued.binding_id),
        model_id: queued.model_id,
        effort: summary.requested_effort,
        access_mode: Some(access_mode),
        prompt: queued.text,
        client_intent_id: queued.id,
    };
    match runner.start_turn(req) {
        Ok(_) => {
            handle.track_active_child(child_chat_id);
            watchdog.track_running(project_id, child_chat_id, false, now);
            DrainOutcome::Dispatched {
                parent_chat_id: summary.parent_chat_id,
            }
        }
        Err(_) => {
            clear_child_queued_prompts(&handle.database, project_id, child_chat_id);
            let _ = transition_subthread_state(
                &handle.database,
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
            );
            DrainOutcome::Failed {
                parent_chat_id: summary.parent_chat_id,
            }
        }
    }
}
