//! Per-frame transcript preparation cache (`#1420`).
//!
//! Caches chronological turn folding, rewind impact flags, resolved harness authors, and
//! cumulative item base offsets across scroll, hover, focus, and shimmer frames whenever
//! the loaded chat page, earlier pages, display preferences, and harness catalog are unchanged.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{AcpChatPage, ItemContent, TurnProjection};
use sage_ui_model::TurnViewModel;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::earlier_turns::EarlierTurnsState;
use super::folded_attempts::{RetryFolding, compute_retry_folding};
use super::tool_families::{ToolFamily, tool_family};
use crate::state::{LoadedChat, WorkbenchState, is_edit_made, resolve_harness_id_for_binding};

/// What goes away when a chat is rewound to before a turn.
#[derive(Clone, Copy, Default)]
pub(super) struct RemovedByRewind {
    pub turns: usize,
    pub has_file_changes: bool,
    pub has_command_changes: bool,
    pub next_turn_has_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrepCacheKey {
    chat_id: String,
    projection_revision: u64,
    earlier_pages_len: usize,
    display: TranscriptDisplayPrefs,
    harnesses_len: usize,
}

pub(super) struct PreparedTranscript {
    pub retry_folding: RetryFolding,
    pub removed: Vec<RemovedByRewind>,
    pub author_harness_ids: Vec<Option<String>>,
    pub base_offsets: Vec<usize>,
    pub parent_chat_exists: bool,
}

#[derive(Default)]
pub(super) struct TranscriptPrepCache {
    key: Option<PrepCacheKey>,
    page_ref: Option<Weak<AcpChatPage>>,
    prepared: Option<Arc<PreparedTranscript>>,
    build_count: u64,
}

impl TranscriptPrepCache {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.page_ref = None;
        self.prepared = None;
    }

    pub(super) fn get_or_prepare(
        &mut self,
        chat_id: &str,
        chat: &LoadedChat,
        earlier_turns: &EarlierTurnsState,
        state: &WorkbenchState,
        chrono_turns: &[(&TurnViewModel, &TurnProjection, bool)],
    ) -> Arc<PreparedTranscript> {
        let key = PrepCacheKey {
            chat_id: chat_id.to_owned(),
            projection_revision: state.projection_revision,
            earlier_pages_len: earlier_turns.pages.len(),
            display: state.transcript_display,
            harnesses_len: state.harnesses.len(),
        };
        if self.key.as_ref() == Some(&key)
            && self
                .page_ref
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|cached| Arc::ptr_eq(&cached, &chat.page))
            && let Some(prepared) = &self.prepared
        {
            return Arc::clone(prepared);
        }
        let retry_folding = compute_retry_folding(chrono_turns, state.transcript_display);
        let removed = compute_removed_by_rewind(chrono_turns);
        let harnesses = &state.harnesses;
        let author_harness_ids: Vec<Option<String>> = chrono_turns
            .iter()
            .map(|(_, turn, _)| {
                let mut sessions = std::iter::once(chat.page.as_ref())
                    .chain(earlier_turns.pages.iter().map(|entry| &entry.page))
                    .flat_map(|page| page.sessions.as_slice());
                let session = sessions.find(|session| session.id == turn.session_id)?;
                resolve_harness_id_for_binding(harnesses, session.binding_id.as_str())
            })
            .collect();
        let mut offset = 0usize;
        let base_offsets: Vec<usize> = chrono_turns
            .iter()
            .map(|(_, turn, _)| {
                let before = offset;
                offset += turn.items.as_slice().len();
                before
            })
            .collect();
        let parent_chat_exists = chat.page.forked_from.as_ref().is_none_or(|parent| {
            let projects = state.projects.iter().chain(&state.unscoped_chats);
            let mut chats = projects.flat_map(|project| {
                let open = project.rail_chats.iter().map(|c| &c.id);
                open.chain(project.rail_archived.iter().map(|c| &c.id))
            });
            if chats.any(|id| id == parent.as_str()) {
                return true;
            }
            if state
                .thread_list()
                .rows()
                .iter()
                .any(|row| row.chat_ids.iter().any(|id| id == parent.as_str()))
            {
                return true;
            }
            state.active_host_id().is_local()
                && sage_acp_store::chat_exists(state.runtime.engine().database(), parent.as_str())
                    .unwrap_or(false)
        });
        let prepared = Arc::new(PreparedTranscript {
            retry_folding,
            removed,
            author_harness_ids,
            base_offsets,
            parent_chat_exists,
        });
        self.key = Some(key);
        self.page_ref = Some(Arc::downgrade(&chat.page));
        self.prepared = Some(Arc::clone(&prepared));
        self.build_count = self.build_count.saturating_add(1);
        prepared
    }
}

fn compute_removed_by_rewind(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
) -> Vec<RemovedByRewind> {
    let mut sessions = HashMap::<&str, (RemovedByRewind, bool)>::new();
    let removed = turns.iter().rev().map(|(_, turn, _)| {
        let session = turn.session_id.as_str();
        let (removed, next_has_target) = sessions.entry(session).or_default();
        let items = turn.items.as_slice();
        let changes = items.iter().filter(|item| is_edit_made(item));
        let changes = changes.filter_map(|item| match &item.content {
            ItemContent::FileChangeDiff { changes, .. } => Some(changes.as_slice()),
            _ => None,
        });
        for change in changes.flatten() {
            removed.has_command_changes |= change.by_command;
            removed.has_file_changes |= !change.by_command;
        }
        removed.has_file_changes |= items.iter().any(|item| {
            let ItemContent::ToolCall { presentation, .. } = &item.content else {
                return false;
            };
            item.tool_state == Some(ToolState::Completed)
                && tool_family(presentation) == ToolFamily::Edited
        });
        removed.turns += 1;
        removed.next_turn_has_target = std::mem::replace(next_has_target, turn.conversation_target);
        *removed
    });
    let mut removed: Vec<_> = removed.collect();
    removed.reverse();
    removed
}
