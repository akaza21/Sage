//! Per-turn rewind impact calculation helpers for `TranscriptPrepCache` (`#1420`).

use std::collections::HashMap;

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, TurnProjection};

use super::super::tool_families::{ToolFamily, tool_family};
use sage_gpui_core::state::is_edit_made;

/// What goes away when a chat is rewound to before a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemovedByRewind {
    pub turns: usize,
    pub has_file_changes: bool,
    pub has_command_changes: bool,
    pub next_turn_has_target: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct TurnRewindContrib {
    pub(super) session_id: String,
    pub(super) has_file_changes: bool,
    pub(super) has_command_changes: bool,
    pub(super) conversation_target: bool,
}

pub(super) fn turn_rewind_contrib(turn: &TurnProjection) -> TurnRewindContrib {
    let items = turn.items.as_slice();
    let mut has_file_changes = false;
    let mut has_command_changes = false;
    for item in items {
        if is_edit_made(item)
            && let ItemContent::FileChangeDiff { changes, .. } = &item.content
        {
            for change in changes.as_slice() {
                has_command_changes |= change.by_command;
                has_file_changes |= !change.by_command;
            }
        }
        if !has_file_changes
            && item.tool_state == Some(ToolState::Completed)
            && let ItemContent::ToolCall { presentation, .. } = &item.content
            && tool_family(presentation) == ToolFamily::Edited
        {
            has_file_changes = true;
        }
    }
    TurnRewindContrib {
        session_id: turn.session_id.as_str().to_owned(),
        has_file_changes,
        has_command_changes,
        conversation_target: turn.conversation_target,
    }
}

pub(super) fn combine_removed_by_rewind(contribs: &[TurnRewindContrib]) -> Vec<RemovedByRewind> {
    let mut sessions = HashMap::<&str, (RemovedByRewind, bool)>::new();
    let mut removed: Vec<_> = contribs
        .iter()
        .rev()
        .map(|contrib| {
            let (entry, next_has_target) = sessions.entry(contrib.session_id.as_str()).or_default();
            entry.has_file_changes |= contrib.has_file_changes;
            entry.has_command_changes |= contrib.has_command_changes;
            entry.turns += 1;
            entry.next_turn_has_target =
                std::mem::replace(next_has_target, contrib.conversation_target);
            *entry
        })
        .collect();
    removed.reverse();
    removed
}
