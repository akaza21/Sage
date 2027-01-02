use std::collections::HashMap;

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use crate::adapter_pump::events::DurableAdapterEvent;

type ChildCommitKey = (String, String, String);

pub(super) struct CommittedChildSummary {
    pub(super) payload_bytes: usize,
    pub(super) payload_digest: String,
    pub(super) lifecycle: ItemLifecycle,
    pub(super) tool_state: Option<ToolState>,
    pub(super) role: Option<ChildTextRole>,
}

pub(super) fn child_key(
    child_thread_id: &str,
    child_turn_id: &str,
    item_id: &str,
) -> ChildCommitKey {
    (
        child_thread_id.to_owned(),
        child_turn_id.to_owned(),
        item_id.to_owned(),
    )
}

pub(super) fn record_committed_children(
    committed: &mut HashMap<ChildCommitKey, CommittedChildSummary>,
    events: &[DurableAdapterEvent],
    child_bytes: &[usize],
) {
    let max_tracked = LIMITS.wire.items_per_turn as usize;
    for (event, &payload_bytes) in events.iter().zip(child_bytes) {
        let DurableAdapterEvent::ChildLiveItem {
            child_thread_id,
            child_turn_id,
            item_id,
            role,
            lifecycle,
            tool_state,
            payload_digest,
            ..
        } = event
        else {
            continue;
        };
        let key = child_key(
            child_thread_id.as_str(),
            child_turn_id.as_str(),
            item_id.as_str(),
        );
        if committed.len() < max_tracked || committed.contains_key(&key) {
            committed.insert(
                key,
                CommittedChildSummary {
                    payload_bytes,
                    payload_digest: payload_digest.clone(),
                    lifecycle: *lifecycle,
                    tool_state: *tool_state,
                    role: *role,
                },
            );
        }
    }
}

pub(super) fn matches_committed_child(
    committed: &HashMap<ChildCommitKey, CommittedChildSummary>,
    event: &DurableAdapterEvent,
) -> bool {
    let DurableAdapterEvent::ChildLiveItem {
        child_thread_id,
        child_turn_id,
        item_id,
        role,
        lifecycle,
        tool_state,
        payload_digest,
        ..
    } = event
    else {
        return false;
    };
    if lifecycle.is_terminal() || payload_digest.is_empty() {
        return false;
    }
    let key = child_key(
        child_thread_id.as_str(),
        child_turn_id.as_str(),
        item_id.as_str(),
    );
    let Some(prev) = committed.get(&key) else {
        return false;
    };
    prev.lifecycle == *lifecycle
        && prev.tool_state == *tool_state
        && prev.role == role.or(prev.role)
        && prev.payload_digest == *payload_digest
}

pub(super) fn committed_child_delta(
    committed: &HashMap<ChildCommitKey, CommittedChildSummary>,
    event: &DurableAdapterEvent,
    payload_bytes: usize,
) -> Option<usize> {
    let DurableAdapterEvent::ChildLiveItem {
        child_thread_id,
        child_turn_id,
        item_id,
        ..
    } = event
    else {
        return None;
    };
    let key = child_key(
        child_thread_id.as_str(),
        child_turn_id.as_str(),
        item_id.as_str(),
    );
    committed
        .get(&key)
        .map(|prev| payload_bytes.abs_diff(prev.payload_bytes))
}

pub(super) fn replaceable_child_index<'a>(
    mut same_turn: impl Iterator<Item = (usize, &'a DurableAdapterEvent)>,
    child_thread_id: &str,
    child_turn_id: &str,
    item_id: &str,
) -> Option<usize> {
    same_turn
        .by_ref()
        .take_while(|(_, event)| {
            !matches!(
                event,
                DurableAdapterEvent::ChildTurnStatus {
                    child_thread_id: barrier,
                    ..
                } if barrier.as_str() == child_thread_id
            )
        })
        .find(|(_, event)| {
            matches!(
                event,
                DurableAdapterEvent::ChildLiveItem {
                    child_thread_id: c_thread,
                    child_turn_id: c_turn,
                    item_id: c_item,
                    ..
                } if c_thread.as_str() == child_thread_id
                    && c_turn.as_str() == child_turn_id
                    && c_item.as_str() == item_id
            )
        })
        .map(|(index, _)| index)
}

pub(crate) fn prepare_child_replacement(
    old: &mut DurableAdapterEvent,
    next: &mut DurableAdapterEvent,
) -> bool {
    let (
        DurableAdapterEvent::ChildLiveItem {
            role: old_role,
            lifecycle: old_lifecycle,
            now_millis: old_now,
            ..
        },
        DurableAdapterEvent::ChildLiveItem {
            role: next_role,
            lifecycle: next_lifecycle,
            now_millis: next_now,
            ..
        },
    ) = (old, next)
    else {
        return true;
    };
    if old_lifecycle.is_terminal() && !next_lifecycle.is_terminal() {
        *old_now = (*old_now).max(*next_now);
        return false;
    }
    *next_role = next_role.or(*old_role);
    *next_now = (*old_now).max(*next_now);
    true
}
