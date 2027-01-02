//! Per-turn rewind impact calculation helpers for `TranscriptPrepCache` (`#1420`).

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, SessionProjection, TurnProjection};

use super::super::tool_families::{ToolFamily, tool_family};
use sage_gpui_core::state::is_edit_made;

/// Upper bound on intra-chat `resumes_session_id` hops walked when grouping continuation chains
/// (matches `LIMITS.durable.sessions_per_chat`).
const MAX_CONTINUATION_CHAIN_DEPTH: usize = 128;

/// What goes away when a chat is rewound to before a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemovedByRewind {
    pub turns: usize,
    pub has_file_changes: bool,
    pub has_command_changes: bool,
    pub next_turn_has_target: bool,
}

impl RemovedByRewind {
    /// Computes per-turn rewind impact across intra-chat continuation chains
    /// (`SessionProjection.resumes_session_id`) for chronological turns.
    pub fn for_chronological_turns(
        turns: &[&TurnProjection],
        sessions: &[&SessionProjection],
    ) -> Vec<Self> {
        let contribs: Vec<_> = turns.iter().map(|turn| turn_rewind_contrib(turn)).collect();
        let chain_roots = session_chain_roots(sessions.iter().copied());
        combine_removed_by_rewind(&contribs, &chain_roots)
    }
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

/// Maps each session ID in `sessions` to the earliest ancestor ID of its intra-chat
/// `resumes_session_id` continuation chain (bounded and cycle-safe).
pub(super) fn session_chain_roots<'a>(
    sessions: impl IntoIterator<Item = &'a SessionProjection>,
) -> HashMap<String, String> {
    let mut by_id: HashMap<&'a str, &'a SessionProjection> = HashMap::new();
    for session in sessions {
        by_id.entry(session.id.as_str()).or_insert(session);
    }
    let mut roots = HashMap::with_capacity(by_id.len());
    for (&id, &session) in &by_id {
        let mut cur_id = id;
        let mut cur = Some(session);
        let mut seen = HashSet::new();
        seen.insert(cur_id);
        for _ in 0..MAX_CONTINUATION_CHAIN_DEPTH {
            let Some(sess) = cur else {
                break;
            };
            let Some(parent_id) = sess.resumes_session_id.as_ref().map(|p| p.as_str()) else {
                break;
            };
            if let Some(&parent) = by_id.get(parent_id)
                && parent.binding_id != sess.binding_id
            {
                break;
            }
            if !seen.insert(parent_id) {
                break;
            }
            cur_id = parent_id;
            cur = by_id.get(parent_id).copied();
        }
        roots.insert(id.to_owned(), cur_id.to_owned());
    }
    roots
}

/// Returns the set of session IDs belonging to `current_session_id`'s intra-chat
/// `resumes_session_id` continuation chain (head plus all resumed ancestors).
pub(in super::super) fn head_continuation_chain<'a>(
    current_session_id: Option<&'a str>,
    sessions: impl IntoIterator<Item = &'a SessionProjection>,
) -> HashSet<&'a str> {
    let mut chain = HashSet::new();
    let Some(head_id) = current_session_id else {
        return chain;
    };
    let mut by_id: HashMap<&'a str, &'a SessionProjection> = HashMap::new();
    for session in sessions {
        by_id.entry(session.id.as_str()).or_insert(session);
    }
    let head_binding = by_id.get(head_id).map(|s| s.binding_id.as_str());
    let mut cur_id = head_id;
    chain.insert(cur_id);
    for _ in 0..MAX_CONTINUATION_CHAIN_DEPTH {
        let Some(&sess) = by_id.get(cur_id) else {
            break;
        };
        let Some(parent_id) = sess.resumes_session_id.as_ref().map(|p| p.as_str()) else {
            break;
        };
        if let Some(expected_binding) = head_binding
            && let Some(&parent) = by_id.get(parent_id)
            && parent.binding_id.as_str() != expected_binding
        {
            break;
        }
        if !chain.insert(parent_id) {
            break;
        }
        cur_id = parent_id;
    }
    chain
}

pub(super) fn session_chain_signature<'a>(
    sessions: impl IntoIterator<Item = &'a SessionProjection>,
) -> u64 {
    let mut links: Vec<(&str, Option<&str>)> = sessions
        .into_iter()
        .map(|s| {
            (
                s.id.as_str(),
                s.resumes_session_id.as_ref().map(|p| p.as_str()),
            )
        })
        .collect();
    links.sort_unstable();
    links.dedup();
    let mut h = DefaultHasher::new();
    links.hash(&mut h);
    h.finish()
}

pub(super) fn combine_removed_by_rewind(
    contribs: &[TurnRewindContrib],
    chain_roots: &HashMap<String, String>,
) -> Vec<RemovedByRewind> {
    let mut chains = HashMap::<&str, (RemovedByRewind, bool)>::new();
    let mut removed: Vec<_> = contribs
        .iter()
        .rev()
        .map(|contrib| {
            let root = chain_roots
                .get(contrib.session_id.as_str())
                .map_or(contrib.session_id.as_str(), String::as_str);
            let (entry, next_has_target) = chains.entry(root).or_default();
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
