//! Incremental per-frame transcript preparation cache (`#1420`).
//!
//! Caches chronological turn folding, rewind impact flags, resolved harness authors, and
//! cumulative item base offsets across scroll, hover, focus, shimmer, and streaming frames:
//! - Keys on `earlier_turns.revision` and `newest_unloaded` (never `pages.len()`), preventing
//!   stale-slice out-of-bounds panics when the 6-page sliding window shifts.
//! - Reuses settled older-turn prefixes incrementally during active streaming (`O(1)` per token
//!   instead of `O(T × S × H)`).
//! - Never runs synchronous SQLite queries on the GPUI render thread (`parent_chat_exists` falls
//!   back to an async background lookup).

mod rewind;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Weak};

use gpui::Task;
use sage_acp_protocol::contract::EntityRevision;
use sage_acp_store::{AcpChatPage, SessionProjection, TurnProjection};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::id::HostId;
use sage_ui_model::TurnViewModel;
use sage_workbench_store::TranscriptDisplayPrefs;

pub use self::rewind::RemovedByRewind;
pub(super) use self::rewind::head_continuation_chain;
use self::rewind::{
    TurnRewindContrib, combine_removed_by_rewind, session_chain_roots, session_chain_signature,
    turn_rewind_contrib,
};
use super::earlier_turns::EarlierTurnsState;
use super::folded_attempts::{RetryFolding, compute_retry_folding_incremental};
use sage_gpui_core::state::{LoadedChat, WorkbenchState, resolve_harness_id_for_binding};

/// Lightweight instrumentation counters for transcript preparation (`#1420`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PrepCounters {
    pub cache_hits: u64,
    pub full_builds: u64,
    pub incremental_builds: u64,
    pub turns_examined: u64,
    pub turns_prepared: u64,
    pub markdown_parsed: u64,
    pub turns_drawn: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct CachedTurnKey {
    turn_id: String,
    revision: EntityRevision,
    from_newest_page: bool,
    item_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrepCacheKey {
    chat_id: String,
    host_id: HostId,
    earlier_revision: u64,
    newest_unloaded: bool,
    display: TranscriptDisplayPrefs,
    harnesses_sig: u64,
    parent_chat_exists: bool,
    session_chain_sig: u64,
}

/// Observable black-box summary of a prepared transcript snapshot (`#1420`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreparedTranscriptSummary {
    pub turn_count: usize,
    pub visible_rows: usize,
    pub parent_chat_exists: bool,
}

pub(super) struct PreparedTranscript {
    pub(super) retry_folding: RetryFolding,
    pub(super) removed: Arc<Vec<RemovedByRewind>>,
    pub(super) author_harness_ids: Vec<Option<String>>,
    pub(super) base_offsets: Vec<usize>,
    pub(super) parent_chat_exists: bool,
}

#[derive(Default)]
pub struct TranscriptPrepCache {
    key: Option<PrepCacheKey>,
    page_ref: Option<Weak<AcpChatPage>>,
    turn_keys: Vec<CachedTurnKey>,
    rewind_contribs: Vec<TurnRewindContrib>,
    prepared: Option<Arc<PreparedTranscript>>,
    parent_exists: HashMap<(HostId, String), bool>,
    parent_check_in_flight: Option<(HostId, String)>,
    pub(super) parent_check_task: Option<Task<()>>,
    pub(super) parent_exists_rev: u64,
    counters: PrepCounters,
}

impl TranscriptPrepCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.page_ref = None;
        self.turn_keys.clear();
        self.rewind_contribs.clear();
        self.prepared = None;
        self.parent_check_in_flight = None;
        self.parent_check_task = None;
    }

    pub fn counters(&self) -> PrepCounters {
        self.counters
    }

    pub fn prepare_summary(
        &mut self,
        chat_id: &str,
        chat: &LoadedChat,
        earlier_turns: &EarlierTurnsState,
        state: &WorkbenchState,
        chrono_turns: &[(&TurnViewModel, &TurnProjection, bool)],
    ) -> PreparedTranscriptSummary {
        let prepared = self.get_or_prepare(chat_id, chat, earlier_turns, state, chrono_turns);
        PreparedTranscriptSummary {
            turn_count: prepared.removed.len(),
            visible_rows: prepared
                .retry_folding
                .without_row
                .iter()
                .filter(|&&w| !w)
                .count(),
            parent_chat_exists: prepared.parent_chat_exists,
        }
    }

    pub(super) fn note_turns_drawn(&mut self, drawn: usize) {
        self.counters.turns_drawn = self.counters.turns_drawn.saturating_add(drawn as u64);
    }

    /// Returns `(host, parent_chat_id)` if an async local DB existence check should be spawned
    /// (so `get_or_prepare` never executes synchronous SQLite queries on the UI render thread).
    pub(super) fn take_pending_parent_lookup(
        &mut self,
        chat: &LoadedChat,
        state: &WorkbenchState,
    ) -> Option<(HostId, String)> {
        let parent = chat.page.forked_from.as_ref()?.as_str();
        if parent_exists_in_memory(state, parent) {
            return None;
        }
        let host = state.active_host_id();
        if !host.is_local() {
            return None;
        }
        let lookup_key = (host, parent.to_owned());
        if self.parent_exists.contains_key(&lookup_key)
            || self.parent_check_in_flight.as_ref() == Some(&lookup_key)
        {
            return None;
        }
        self.parent_check_in_flight = Some(lookup_key.clone());
        Some(lookup_key)
    }

    pub(super) fn record_parent_exists(
        &mut self,
        host: HostId,
        parent_id: String,
        exists: bool,
    ) -> bool {
        let key = (host, parent_id);
        if self.parent_check_in_flight.as_ref() == Some(&key) {
            self.parent_check_in_flight = None;
            self.parent_check_task = None;
        }
        let prev = self.parent_exists.insert(key, exists);
        if prev != Some(exists) {
            self.parent_exists_rev = self.parent_exists_rev.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub(super) fn get_or_prepare(
        &mut self,
        chat_id: &str,
        chat: &LoadedChat,
        earlier_turns: &EarlierTurnsState,
        state: &WorkbenchState,
        chrono_turns: &[(&TurnViewModel, &TurnProjection, bool)],
    ) -> Arc<PreparedTranscript> {
        let host_id = state.active_host_id();
        let parent_chat_exists = chat.page.forked_from.as_ref().is_none_or(|parent| {
            parent_exists_in_memory(state, parent.as_str())
                || self
                    .parent_exists
                    .get(&(host_id, parent.as_str().to_owned()))
                    .copied()
                    .unwrap_or(false)
        });
        let key = PrepCacheKey {
            chat_id: chat_id.to_owned(),
            host_id,
            earlier_revision: earlier_turns.revision,
            newest_unloaded: earlier_turns.newest_unloaded,
            display: state.transcript_display,
            harnesses_sig: harnesses_signature(&state.harnesses),
            parent_chat_exists,
            session_chain_sig: session_chain_signature(all_sessions(chat, earlier_turns)),
        };
        let key_matches = self.key.as_ref() == Some(&key);
        if key_matches
            && self
                .page_ref
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|cached| Arc::ptr_eq(&cached, &chat.page))
            && let Some(prepared) = &self.prepared
            && prepared.removed.len() == chrono_turns.len()
        {
            self.counters.cache_hits = self.counters.cache_hits.saturating_add(1);
            return Arc::clone(prepared);
        }

        let len = chrono_turns.len();
        let prefix_len = if key_matches && self.prepared.is_some() {
            matching_prefix_len(&self.turn_keys, chrono_turns)
        } else {
            0
        };

        let (retry_folding, fold_start) = match self.prepared.as_deref() {
            Some(prev) if prefix_len > 0 => {
                let start = safe_fold_prefix(&prev.retry_folding, prefix_len);
                let folding = compute_retry_folding_incremental(
                    chrono_turns,
                    state.transcript_display,
                    Some(&prev.retry_folding),
                    start,
                );
                (folding, start)
            }
            _ => (
                compute_retry_folding_incremental(chrono_turns, state.transcript_display, None, 0),
                0,
            ),
        };

        let mut author_harness_ids = Vec::with_capacity(len);
        if let Some(prev) = self.prepared.as_deref()
            && prefix_len > 0
        {
            author_harness_ids.extend(prev.author_harness_ids[..prefix_len].iter().cloned());
        }
        if prefix_len < len {
            let session_harnesses =
                build_session_harness_map(chat, earlier_turns, &state.harnesses);
            for (_, turn, _) in &chrono_turns[prefix_len..] {
                let hid = session_harnesses
                    .get(turn.session_id.as_str())
                    .and_then(|v| v.clone());
                author_harness_ids.push(hid);
            }
        }

        let mut base_offsets = Vec::with_capacity(len);
        let mut offset = if let Some(prev) = self.prepared.as_deref()
            && prefix_len > 0
        {
            base_offsets.extend_from_slice(&prev.base_offsets[..prefix_len]);
            prev.base_offsets[prefix_len - 1]
                .saturating_add(self.turn_keys[prefix_len - 1].item_count)
        } else {
            0
        };
        for (_, turn, _) in &chrono_turns[prefix_len..] {
            base_offsets.push(offset);
            offset = offset.saturating_add(turn.items.as_slice().len());
        }

        let mut new_contribs = Vec::with_capacity(len);
        if prefix_len > 0 {
            new_contribs.extend(self.rewind_contribs[..prefix_len].iter().cloned());
        }
        for (_, turn, _) in &chrono_turns[prefix_len..] {
            new_contribs.push(turn_rewind_contrib(turn));
        }

        let tail_contrib_unchanged = self.prepared.is_some()
            && prefix_len > 0
            && len == self.rewind_contribs.len()
            && new_contribs[prefix_len..] == self.rewind_contribs[prefix_len..];
        let removed = if tail_contrib_unchanged && let Some(prev) = self.prepared.as_deref() {
            Arc::clone(&prev.removed)
        } else {
            let chain_roots = session_chain_roots(all_sessions(chat, earlier_turns));
            Arc::new(combine_removed_by_rewind(&new_contribs, &chain_roots))
        };

        let mut new_keys = Vec::with_capacity(len);
        if prefix_len > 0 {
            new_keys.extend(self.turn_keys[..prefix_len].iter().cloned());
        }
        for (_, turn, is_newest) in &chrono_turns[prefix_len..] {
            new_keys.push(CachedTurnKey {
                turn_id: turn.id.as_str().to_owned(),
                revision: turn.revision,
                from_newest_page: *is_newest,
                item_count: turn.items.as_slice().len(),
            });
        }

        let prepared = Arc::new(PreparedTranscript {
            retry_folding,
            removed,
            author_harness_ids,
            base_offsets,
            parent_chat_exists,
        });
        if prefix_len > 0 {
            self.counters.incremental_builds = self.counters.incremental_builds.saturating_add(1);
        } else {
            self.counters.full_builds = self.counters.full_builds.saturating_add(1);
        }
        let examined = len.saturating_sub(fold_start.min(prefix_len));
        let updated = len.saturating_sub(prefix_len);
        self.counters.turns_examined = self.counters.turns_examined.saturating_add(examined as u64);
        self.counters.turns_prepared = self.counters.turns_prepared.saturating_add(updated as u64);

        self.key = Some(key);
        self.page_ref = Some(Arc::downgrade(&chat.page));
        self.turn_keys = new_keys;
        self.rewind_contribs = new_contribs;
        self.prepared = Some(Arc::clone(&prepared));
        prepared
    }
}

fn parent_exists_in_memory(state: &WorkbenchState, parent: &str) -> bool {
    let projects = state.projects.iter().chain(&state.unscoped_chats);
    let mut chats = projects.flat_map(|project| {
        let open = project.rail_chats.iter().map(|c| &c.id);
        open.chain(project.rail_archived.iter().map(|c| &c.id))
    });
    if chats.any(|id| id == parent) {
        return true;
    }
    state
        .thread_list()
        .rows()
        .iter()
        .any(|row| row.chat_ids.iter().any(|id| id == parent))
}

fn harnesses_signature(harnesses: &[HarnessDefinition]) -> u64 {
    let mut h = DefaultHasher::new();
    harnesses.len().hash(&mut h);
    for harness in harnesses {
        harness.id.hash(&mut h);
        harness.binding_id.hash(&mut h);
    }
    h.finish()
}

fn matching_prefix_len(
    cached: &[CachedTurnKey],
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
) -> usize {
    cached
        .iter()
        .zip(turns.iter())
        .take_while(|(prev, (_, turn, is_newest))| {
            prev.turn_id == turn.id.as_str()
                && prev.revision == turn.revision
                && prev.from_newest_page == *is_newest
                && prev.item_count == turn.items.as_slice().len()
        })
        .count()
}

fn safe_fold_prefix(prev: &RetryFolding, prefix_len: usize) -> usize {
    let mut start = prefix_len.saturating_sub(1);
    while start > 0 && prev.folded_into_next[start - 1] {
        start -= 1;
    }
    start
}

fn all_sessions<'a>(
    chat: &'a LoadedChat,
    earlier_turns: &'a EarlierTurnsState,
) -> impl Iterator<Item = &'a SessionProjection> {
    std::iter::once(chat.page.as_ref())
        .chain(earlier_turns.pages.iter().map(|entry| &entry.page))
        .flat_map(|page| page.sessions.as_slice())
}

fn build_session_harness_map<'a>(
    chat: &'a LoadedChat,
    earlier_turns: &'a EarlierTurnsState,
    harnesses: &[HarnessDefinition],
) -> HashMap<&'a str, Option<String>> {
    let mut map = HashMap::new();
    for session in all_sessions(chat, earlier_turns) {
        map.entry(session.id.as_str()).or_insert_with(|| {
            resolve_harness_id_for_binding(harnesses, session.binding_id.as_str())
        });
    }
    map
}
