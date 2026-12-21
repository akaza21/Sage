use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_workbench_store::{
    SubthreadState, TransitionRequest, WaitReason, WakeMode, chat_turn_snapshot,
    flush_last_progress_at, get_delegated_subthread, list_delegated_subthreads,
    transition_subthread_state,
};
use tokio::time::Instant;

use super::runner::{ChildOwnerRef, DelegationNotice};
use super::supervisor_handle::DelegationHandle;
pub(super) use super::supervisor_queue::apply_child_progress;
use super::supervisor_queue::{
    DrainOutcome, apply_watchdog_timeout, clear_child_queued_prompts,
    drain_next_queued_child_prompt,
};
use super::wake::{DeliveryOutcome, execute_parent_delivery};
use super::watchdog::{WatchdogAction, WatchdogActionKind, WatchdogTracker};

pub(super) struct ChildTurnTransition {
    pub parent_chat_id: String,
    pub running: bool,
    pub completed: bool,
    pub settled: bool,
    pub notify_waiters: bool,
    pub schedule_wake: bool,
    pub clear_stalled: bool,
}

pub(super) fn apply_child_turn_notice(
    database: &Database,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    now_instant: Instant,
) -> Option<ChildTurnTransition> {
    let summary = get_delegated_subthread(database, project_id, child_chat_id)
        .ok()
        .flatten()?;
    let snap = chat_turn_snapshot(database, project_id, child_chat_id).ok()?;
    let now_ms = now_millis();
    let waiting_tool = snap.latest_turn_state.as_deref() == Some("waitingTool");
    let (target_state, state_reason, wait_reason, inc_gen, trigger_wake) =
        if snap.has_pending_approval {
            (
                SubthreadState::Waiting,
                None,
                Some(WaitReason::Approval),
                false,
                false,
            )
        } else {
            match snap.latest_turn_state.as_deref() {
                Some("waitingUser") => (
                    SubthreadState::Waiting,
                    None,
                    Some(WaitReason::Input),
                    true,
                    true,
                ),
                Some(
                    "queued" | "sending" | "running" | "waitingModel" | "waitingTool"
                    | "waitingApproval" | "cancelling",
                ) => (SubthreadState::Running, None, None, false, false),
                Some("completed") => (SubthreadState::Completed, None, None, true, true),
                Some("failed" | "interrupted" | "deliveryUnknown") => (
                    SubthreadState::Failed,
                    Some(snap.latest_terminal_reason.as_deref().unwrap_or("other")),
                    None,
                    true,
                    true,
                ),
                Some("cancelled") => (
                    SubthreadState::Cancelled,
                    Some("cancelledByUser"),
                    None,
                    true,
                    true,
                ),
                _ => return None,
            }
        };

    if target_state == SubthreadState::Running && summary.state == SubthreadState::Running {
        // Hardening H2: track progress in memory; flush to SQLite at most every 15 s.
        if watchdog.record_progress(project_id, child_chat_id, waiting_tool, now_instant) {
            let _ = flush_last_progress_at(database, project_id, child_chat_id, now_ms);
        }
        return Some(ChildTurnTransition {
            parent_chat_id: summary.parent_chat_id,
            running: true,
            completed: false,
            settled: false,
            notify_waiters: false,
            schedule_wake: false,
            clear_stalled: true,
        });
    }
    if target_state == summary.state && wait_reason == summary.wait_reason {
        return None;
    }
    let allowed_from: &[SubthreadState] =
        if target_state.is_settled() || target_state == SubthreadState::Waiting {
            &[
                SubthreadState::Queued,
                SubthreadState::Starting,
                SubthreadState::Running,
                SubthreadState::Waiting,
            ]
        } else {
            &[
                SubthreadState::Queued,
                SubthreadState::Starting,
                SubthreadState::Waiting,
            ]
        };
    let outcome = transition_subthread_state(
        database,
        TransitionRequest {
            project_id,
            child_chat_id,
            allowed_from,
            to_state: target_state,
            state_reason,
            wait_reason,
            increment_settle_generation: inc_gen,
            progress_at_ms: Some(now_ms),
        },
    )
    .ok()?;
    if !outcome.applied {
        return None;
    }
    let (settled, notify_waiters) = match target_state {
        SubthreadState::Running => {
            watchdog.track_running(project_id, child_chat_id, waiting_tool, now_instant);
            (false, false)
        }
        SubthreadState::Waiting => {
            watchdog.pause_waiting(child_chat_id);
            (false, true)
        }
        s if s.is_settled() => {
            watchdog.remove(child_chat_id);
            (true, true)
        }
        _ => (false, false),
    };
    Some(ChildTurnTransition {
        parent_chat_id: summary.parent_chat_id,
        running: target_state == SubthreadState::Running,
        completed: target_state == SubthreadState::Completed,
        settled,
        notify_waiters,
        schedule_wake: trigger_wake && summary.wake_mode == WakeMode::Always,
        clear_stalled: true,
    })
}

pub(super) fn finish_cancelled_children(
    handle: &DelegationHandle,
    project_id: &str,
    parent_chat_id: &str,
    ids: &[String],
) {
    for id in ids {
        clear_child_queued_prompts(&handle.database, project_id, id);
        set_stalled(handle, id, false);
        handle.untrack_active_child(id);
    }
    notify_waiters(handle, parent_chat_id);
    prune_waiter_if_idle(handle, project_id, parent_chat_id);
    notify_parent_ui(handle, project_id, parent_chat_id);
}

pub(super) fn handle_parent_terminal_turn(
    handle: &DelegationHandle,
    project_id: &str,
    parent_chat_id: &str,
) {
    if parent_turn_is_terminal(&handle.database, project_id, parent_chat_id) {
        if let Some(runner) = handle.runner() {
            let _ = execute_parent_delivery(
                &handle.database,
                runner.as_ref(),
                project_id,
                parent_chat_id,
            );
        }
        notify_parent_ui(handle, project_id, parent_chat_id);
    }
}

pub(super) fn deliver_parent_wake(
    handle: &DelegationHandle,
    project_id: &str,
    parent_chat_id: &str,
) {
    if let Some(runner) = handle.runner()
        && matches!(
            execute_parent_delivery(
                &handle.database,
                runner.as_ref(),
                project_id,
                parent_chat_id
            ),
            Ok(DeliveryOutcome::StartedTurn { .. }
                | DeliveryOutcome::Steered { .. }
                | DeliveryOutcome::Capped { .. })
        )
    {
        notify_parent_ui(handle, project_id, parent_chat_id);
    }
}

pub(super) fn apply_watchdog_action(
    handle: &DelegationHandle,
    action: WatchdogAction,
) -> Option<(String, String)> {
    match action.kind {
        WatchdogActionKind::MarkStalled => {
            set_stalled(handle, &action.child_chat_id, true);
            if let Ok(Some(s)) =
                get_delegated_subthread(&handle.database, &action.project_id, &action.child_chat_id)
            {
                notify_parent_ui(handle, &action.project_id, &s.parent_chat_id);
            }
            None
        }
        WatchdogActionKind::Timeout => {
            set_stalled(handle, &action.child_chat_id, false);
            handle.untrack_active_child(&action.child_chat_id);
            if let Some(runner) = handle.runner() {
                let _ = runner.cancel(ChildOwnerRef {
                    project_id: action.project_id.clone(),
                    chat_id: action.child_chat_id.clone(),
                });
            }
            let parent_id = apply_watchdog_timeout(
                &handle.database,
                &action.project_id,
                &action.child_chat_id,
            )?;
            notify_waiters(handle, &parent_id);
            prune_waiter_if_idle(handle, &action.project_id, &parent_id);
            notify_parent_ui(handle, &action.project_id, &parent_id);
            Some((action.project_id, parent_id))
        }
    }
}

pub(super) fn set_stalled(handle: &DelegationHandle, child_chat_id: &str, stalled: bool) {
    let mut guard = handle
        .stalled
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stalled {
        guard.insert(child_chat_id.to_owned());
    } else {
        guard.remove(child_chat_id);
    }
}

pub(super) fn notify_waiters(handle: &DelegationHandle, parent_chat_id: &str) {
    if let Some(notify) = handle
        .waiters
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(parent_chat_id)
        .cloned()
    {
        notify.notify_waiters();
    }
}

pub(super) fn prune_waiter_if_idle(
    handle: &DelegationHandle,
    project_id: &str,
    parent_chat_id: &str,
) {
    if let Ok(active) =
        list_delegated_subthreads(&handle.database, project_id, Some(parent_chat_id), true)
        && active.is_empty()
    {
        handle
            .waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(parent_chat_id);
    }
}

pub(super) fn notify_parent_ui(handle: &DelegationHandle, project_id: &str, parent_chat_id: &str) {
    if let Some(sink) = handle
        .notice_sink
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        sink(DelegationNotice {
            project_id: project_id.to_owned(),
            parent_chat_id: parent_chat_id.to_owned(),
        });
    }
}

pub(super) fn parent_turn_is_terminal(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> bool {
    chat_turn_snapshot(database, project_id, parent_chat_id)
        .ok()
        .and_then(|snap| snap.latest_turn_state)
        .is_some_and(|s| {
            matches!(
                s.as_str(),
                "completed" | "interrupted" | "cancelled" | "failed" | "deliveryUnknown"
            )
        })
}

pub(super) fn poll_watchdog_deadlines(
    handle: &DelegationHandle,
    watchdog: &mut WatchdogTracker,
    now: Instant,
) -> Vec<(String, String)> {
    let db = handle.database.clone();
    watchdog
        .poll_expired_with_state(now, |pid, cid| {
            chat_turn_snapshot(&db, pid, cid)
                .ok()
                .map(|snap| snap.latest_turn_state.as_deref() == Some("waitingTool"))
        })
        .into_iter()
        .filter_map(|action| apply_watchdog_action(handle, action))
        .collect()
}

pub(super) fn reconcile_child_turn(
    handle: &DelegationHandle,
    watchdog: &mut WatchdogTracker,
    project_id: &str,
    child_chat_id: &str,
    now: Instant,
) -> Option<String> {
    let tr = apply_child_turn_notice(&handle.database, watchdog, project_id, child_chat_id, now)?;
    if tr.completed {
        match drain_next_queued_child_prompt(handle, watchdog, project_id, child_chat_id, now) {
            DrainOutcome::Dispatched { parent_chat_id } => {
                set_stalled(handle, child_chat_id, false);
                notify_parent_ui(handle, project_id, &parent_chat_id);
                return None;
            }
            DrainOutcome::Failed { parent_chat_id } => {
                handle.untrack_active_child(child_chat_id);
                set_stalled(handle, child_chat_id, false);
                notify_waiters(handle, &parent_chat_id);
                prune_waiter_if_idle(handle, project_id, &parent_chat_id);
                notify_parent_ui(handle, project_id, &parent_chat_id);
                return Some(parent_chat_id);
            }
            DrainOutcome::Empty => {}
        }
    } else if tr.settled {
        clear_child_queued_prompts(&handle.database, project_id, child_chat_id);
    }
    if tr.running {
        handle.track_active_child(child_chat_id);
    } else if tr.settled {
        handle.untrack_active_child(child_chat_id);
    }
    if tr.clear_stalled {
        set_stalled(handle, child_chat_id, false);
    }
    if tr.notify_waiters {
        notify_waiters(handle, &tr.parent_chat_id);
    }
    if tr.settled {
        prune_waiter_if_idle(handle, project_id, &tr.parent_chat_id);
    }
    if tr.notify_waiters || tr.settled || tr.schedule_wake {
        notify_parent_ui(handle, project_id, &tr.parent_chat_id);
    }
    tr.schedule_wake.then_some(tr.parent_chat_id)
}
