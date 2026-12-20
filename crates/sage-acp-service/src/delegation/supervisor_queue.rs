//! FIFO durable prompt queue drain and cleanup for delegated child chats (`Q2`).

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_workbench_store::{
    SubthreadState, TransitionRequest, chat_turn_snapshot, flush_last_progress_at,
    get_delegated_subthread, transition_subthread_state,
};
use tokio::time::Instant;

use crate::chat_queue::ChatQueueStore as _;

use super::runner::ChildTurnRequest;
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
pub(super) fn drain_next_queued_child_prompt(
    handle: &DelegationHandle,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    now: Instant,
) -> DrainOutcome {
    let Ok(Some(queued)) = handle
        .database
        .pop_next_chat_queued_prompt(project_id, child_chat_id)
    else {
        return DrainOutcome::Empty;
    };
    let Some(summary) = get_delegated_subthread(&handle.database, project_id, child_chat_id)
        .ok()
        .flatten()
    else {
        return DrainOutcome::Empty;
    };
    let Some(runner) = handle.runner() else {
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
