use std::borrow::Cow;
use std::collections::HashMap;

use super::{AdapterInboundEvent, ChildLiveItemCommand};

/// Coalesces compatible `ChildLiveItem` deltas targeting the same
/// `(child_thread_id, child_turn_id, item_id)` within a single adapter batch
/// while preserving `observed_sequence` first-arrival order, terminal
/// lifecycle guards, `role` preservation, and ordering relative to
/// `ChildTurnStatus` events.
pub(super) fn coalesce_child_live_events<'a>(
    events: &'a [AdapterInboundEvent],
) -> Cow<'a, [AdapterInboundEvent]> {
    let child_live_count = events
        .iter()
        .filter(|event| matches!(event, AdapterInboundEvent::ChildLiveItem(_)))
        .count();
    if child_live_count <= 1 {
        return Cow::Borrowed(events);
    }
    let mut out: Vec<AdapterInboundEvent> = Vec::with_capacity(events.len());
    // Maps (child_thread_id, child_turn_id, item_id) -> index in `out` since
    // the last ChildTurnStatus barrier for that child_thread_id.
    let mut active_indices: HashMap<(&'a str, &'a str, &'a str), usize> =
        HashMap::with_capacity(child_live_count);
    let mut coalesced_any = false;

    for event in events {
        match event {
            AdapterInboundEvent::ChildLiveItem(next) => {
                let key = (
                    next.child_thread_id.as_str(),
                    next.child_turn_id.as_str(),
                    next.item_id.as_str(),
                );
                if let Some(&idx) = active_indices.get(&key)
                    && let AdapterInboundEvent::ChildLiveItem(prev) = &mut out[idx]
                {
                    merge_live_item(prev, next);
                    coalesced_any = true;
                    continue;
                }
                let idx = out.len();
                active_indices.insert(key, idx);
                out.push(event.clone());
            }
            AdapterInboundEvent::ChildTurnStatus {
                child_thread_id, ..
            } => {
                let cid = child_thread_id.as_str();
                active_indices.retain(|(child, _, _), _| *child != cid);
                out.push(event.clone());
            }
            _ => out.push(event.clone()),
        }
    }

    if coalesced_any {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(events)
    }
}

fn merge_live_item(prev: &mut ChildLiveItemCommand, next: &ChildLiveItemCommand) {
    // Never overwrite a terminal lifecycle with a non-terminal delta (matches
    // `live.rs` settled guard).
    if prev.lifecycle.is_terminal() && !next.lifecycle.is_terminal() {
        prev.now_millis = prev.now_millis.max(next.now_millis);
        return;
    }
    prev.role = next.role.or(prev.role);
    prev.lifecycle = next.lifecycle;
    prev.tool_state = next.tool_state;
    prev.payload = next.payload.clone();
    prev.now_millis = prev.now_millis.max(next.now_millis);
}
