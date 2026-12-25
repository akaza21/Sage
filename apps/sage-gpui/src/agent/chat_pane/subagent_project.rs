//! Bounded projection & caching for full read-only Subagent transcripts (`U1`, `U3`).
//!
//! Chunks turns with >256 items into 256-item `TurnProjection` slices and projects in <=20-slice
//! `AcpChatPage` windows so children with >20 turns or >256-item turns render completely with
//! zero silent drops, cached per `(slot, child_thread_id, snapshot_rev, fingerprint)` (cap 4).

use std::collections::VecDeque;
use std::rc::Rc;

use gpui::{App, Entity, Global, ScrollHandle};
use sage_acp_protocol::codex_protocol::{ChildTranscriptSnapshot, ChildTurn};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, RuntimeEpoch, SafeText, SageAgentSessionId,
    SageChatId, SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    AcpChatPage, ItemOrigin, ItemProjection, TurnProjection, project_child_item_content,
};
use sage_ui_model::{ChatViewModelCache, TurnViewModel};

use super::ChatPane;
use crate::state::SubagentTranscriptView;

pub const SUBAGENT_PAGE_TURNS: usize = 20;
const SUBAGENT_MAX_ITEMS_PER_CHUNK: usize = 256;
const MAX_CACHED_SUBAGENTS: usize = 4;
const MAX_KEPT_SCROLLS: usize = 16;

pub(super) type CacheKey = (String, String, u64, usize, usize, bool);

struct CachedSubagentEntry {
    key: CacheKey,
    projected: Rc<ProjectedChildTranscript>,
    visible_chunks: usize,
    pending_anchor: Option<(f32, f32)>,
}

#[derive(Default)]
struct SubagentViewCache {
    entries: VecDeque<CachedSubagentEntry>,
    scrolls: VecDeque<(String, String, ScrollHandle)>,
}

impl Global for SubagentViewCache {}

pub struct ProjectedChildTranscript {
    pub chunks: Vec<(TurnViewModel, TurnProjection)>,
    pub skipped_items: usize,
}

fn parse_turn_state(raw: &str) -> TurnState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "failed" | "error" => TurnState::Failed,
        "cancelled" | "canceled" => TurnState::Cancelled,
        "interrupted" => TurnState::Interrupted,
        "running" | "in_progress" | "inprogress" => TurnState::Running,
        _ => TurnState::Completed,
    }
}

pub(super) fn snapshot_key(
    slot_tag: &str,
    view: &SubagentTranscriptView,
    snap: &ChildTranscriptSnapshot,
) -> CacheKey {
    let total_items: usize = snap.turns.iter().map(|t| t.items.len()).sum();
    (
        slot_tag.to_owned(),
        view.child_thread_id.clone(),
        view.snapshot_rev,
        snap.turns.len(),
        total_items,
        snap.retention_limited,
    )
}

/// Projects every turn and item of `snapshot` in bounded `<= 256`-item turn slices and
/// `<= 20`-slice `AcpChatPage` batches, returning chronological `(TurnViewModel, TurnProjection)`
/// pairs and the count of any items that failed content decoding (never silently dropped).
pub fn project_child_transcript_chunks(
    snapshot: &ChildTranscriptSnapshot,
    parent_chat_id: &str,
) -> ProjectedChildTranscript {
    let Ok(project_id) = SageProjectId::parse("subagent-proj".to_owned()) else {
        return ProjectedChildTranscript {
            chunks: Vec::new(),
            skipped_items: 0,
        };
    };
    let Some(chat_id) = SageChatId::parse(parent_chat_id.to_owned())
        .or_else(|_| SageChatId::parse("subagent-chat".to_owned()))
        .ok()
    else {
        return ProjectedChildTranscript {
            chunks: Vec::new(),
            skipped_items: 0,
        };
    };
    let Some(session_id) = SageAgentSessionId::parse(format!("sub-{}", snapshot.child_thread_id))
        .or_else(|_| SageAgentSessionId::parse("subagent-session".to_owned()))
        .ok()
    else {
        return ProjectedChildTranscript {
            chunks: Vec::new(),
            skipped_items: 0,
        };
    };
    let (Ok(epoch), Ok(rev), Ok(title), Ok(proj_rev)) = (
        RuntimeEpoch::new(1),
        EntityRevision::new(1),
        SafeText::new("title", "Subagent"),
        ProjectionRevision::new(1),
    ) else {
        return ProjectedChildTranscript {
            chunks: Vec::new(),
            skipped_items: 0,
        };
    };

    let ctx = ChildTurnProjectCtx {
        project_id: &project_id,
        chat_id: &chat_id,
        session_id: &session_id,
        epoch,
        rev,
    };
    let mut all_slices = Vec::with_capacity(snapshot.turns.len());
    let mut skipped_items = 0usize;
    for (t_idx, child_turn) in snapshot.turns.iter().enumerate() {
        project_child_turn_slices(child_turn, t_idx, &ctx, &mut all_slices, &mut skipped_items);
    }

    let mut chunks = Vec::with_capacity(all_slices.len());
    let mut cache = ChatViewModelCache::new();
    for batch in all_slices.chunks(SUBAGENT_PAGE_TURNS) {
        let newest_first: Vec<TurnProjection> = batch.iter().rev().cloned().collect();
        let Ok(bounded_turns) = BoundedVec::new("turns", newest_first) else {
            continue;
        };
        let page = AcpChatPage {
            session_config: None,
            restored_session_config: None,
            session_config_notice: None,
            goal: sage_acp_core::GoalState::Unsupported,
            usage: false,
            session_surface: None,
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            title: title.clone(),
            projection_revision: proj_rev,
            current_session_id: Some(session_id.clone()),
            sessions: BoundedVec::default(),
            turns: bounded_turns,
            next_cursor: None,
            forked_from: None,
            forked_from_turn_id: None,
            imported_history: false,
            child_projection_epoch: 0,
            session_notices: Vec::new(),
        };
        let vm = cache.apply_page(&page).clone();
        chunks.extend(
            vm.turns
                .into_iter()
                .zip(page.turns.as_slice().iter().cloned())
                .rev(),
        );
    }
    ProjectedChildTranscript {
        chunks,
        skipped_items,
    }
}

struct ChildTurnProjectCtx<'a> {
    project_id: &'a SageProjectId,
    chat_id: &'a SageChatId,
    session_id: &'a SageAgentSessionId,
    epoch: RuntimeEpoch,
    rev: EntityRevision,
}

fn project_child_turn_slices(
    child_turn: &ChildTurn,
    t_idx: usize,
    ctx: &ChildTurnProjectCtx<'_>,
    out: &mut Vec<TurnProjection>,
    skipped_items: &mut usize,
) {
    let mut projected_items = Vec::with_capacity(child_turn.items.len());
    for (i_idx, child_item) in child_turn.items.iter().enumerate() {
        let Ok(content) = project_child_item_content(child_item) else {
            *skipped_items += 1;
            continue;
        };
        let Ok(item_id) = SageItemId::parse(format!("sub-item-{t_idx}-{i_idx}-{}", child_item.id))
            .or_else(|_| SageItemId::parse(format!("sub-item-{t_idx}-{i_idx}")))
        else {
            *skipped_items += 1;
            continue;
        };
        projected_items.push((i_idx, child_item, item_id, content));
    }

    let state = parse_turn_state(&child_turn.status);
    let chunk_count = projected_items
        .len()
        .div_ceil(SUBAGENT_MAX_ITEMS_PER_CHUNK)
        .max(1);
    for c_idx in 0..chunk_count {
        let start = c_idx * SUBAGENT_MAX_ITEMS_PER_CHUNK;
        let end = (start + SUBAGENT_MAX_ITEMS_PER_CHUNK).min(projected_items.len());
        let suffix = if c_idx == 0 {
            String::new()
        } else {
            format!("-p{c_idx}")
        };
        let Some(tid) = SageTurnId::parse(format!("sub-turn-{t_idx}-{}{suffix}", child_turn.id))
            .or_else(|_| SageTurnId::parse(format!("sub-turn-{t_idx}{suffix}")))
            .ok()
        else {
            *skipped_items += end.saturating_sub(start);
            continue;
        };
        let mut items = Vec::with_capacity(end.saturating_sub(start));
        for &(i_idx, child_item, ref item_id, ref content) in &projected_items[start..end] {
            items.push(ItemProjection {
                id: item_id.clone(),
                project_id: ctx.project_id.clone(),
                chat_id: ctx.chat_id.clone(),
                session_id: ctx.session_id.clone(),
                turn_id: tid.clone(),
                runtime_epoch: ctx.epoch,
                ordinal: i_idx as u64,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: child_item.lifecycle,
                revision: ctx.rev,
                created_at: 0,
                updated_at: 0,
                terminal_at: child_item.lifecycle.is_terminal().then_some(0),
                tool_state: child_item.tool_state,
                content: content.clone(),
            });
        }
        let Ok(bounded_items) = BoundedVec::new("items", items) else {
            *skipped_items += end.saturating_sub(start);
            continue;
        };
        out.push(TurnProjection {
            id: tid,
            session_id: ctx.session_id.clone(),
            runtime_epoch: ctx.epoch,
            ordinal: (out.len() + 1) as u64,
            state,
            revision: ctx.rev,
            created_at: 0,
            updated_at: 0,
            terminal_at: state.is_terminal().then_some(0),
            usage: None,
            terminal_reason: None,
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            items: bounded_items,
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        });
    }
}

/// The reading place of a subagent, kept while its messages change.
pub(super) fn subagent_scroll(slot_tag: &str, child_thread_id: &str, cx: &mut App) -> ScrollHandle {
    let scrolls = &mut cx.default_global::<SubagentViewCache>().scrolls;
    let is_same = |(slot, child, _): &(String, String, ScrollHandle)| {
        slot == slot_tag && child == child_thread_id
    };
    let scroll = match scrolls
        .iter()
        .position(is_same)
        .and_then(|ix| scrolls.remove(ix))
    {
        Some((_, _, scroll)) => scroll,
        None => ScrollHandle::new(),
    };
    if scrolls.len() >= MAX_KEPT_SCROLLS {
        scrolls.pop_front();
    }
    scrolls.push_back((
        slot_tag.to_owned(),
        child_thread_id.to_owned(),
        scroll.clone(),
    ));
    scroll
}

pub(super) fn cached_projection(
    slot_tag: &str,
    view: &SubagentTranscriptView,
    snap: &ChildTranscriptSnapshot,
    wanted_turn: Option<&str>,
    cx: &mut App,
) -> (Rc<ProjectedChildTranscript>, usize, Option<(f32, f32)>) {
    let key = snapshot_key(slot_tag, view, snap);
    let cache = cx.default_global::<SubagentViewCache>();
    let is_same_subagent =
        |entry: &CachedSubagentEntry| entry.key.0 == key.0 && entry.key.1 == key.1;
    let last = cache.entries.iter().position(is_same_subagent);
    let mut entry = match last.and_then(|ix| cache.entries.remove(ix)) {
        Some(entry) if entry.key == key => entry,
        last => CachedSubagentEntry {
            key,
            projected: Rc::new(project_child_transcript_chunks(snap, &view.parent_chat_id)),
            visible_chunks: last.map_or(SUBAGENT_PAGE_TURNS, |last| last.visible_chunks),
            pending_anchor: None,
        },
    };
    let turns = &entry.projected.chunks;
    let is_wanted = |(_, turn): &(_, TurnProjection)| Some(turn.id.as_str()) == wanted_turn;
    let wanted = turns.iter().position(is_wanted);
    let visible = wanted.map_or(entry.visible_chunks, |ix| {
        entry.visible_chunks.max(turns.len() - ix)
    });
    entry.visible_chunks = visible.min(turns.len());
    let shown = (
        entry.projected.clone(),
        entry.visible_chunks,
        entry.pending_anchor.take(),
    );
    if cache.entries.len() >= MAX_CACHED_SUBAGENTS {
        cache.entries.pop_front();
    }
    cache.entries.push_back(entry);
    shown
}

pub(super) fn load_earlier_subagent_page(key: &CacheKey, pane: &Entity<ChatPane>, cx: &mut App) {
    let scroll = subagent_scroll(&key.0, &key.1, cx);
    let changed = {
        let cache = cx.default_global::<SubagentViewCache>();
        if let Some(entry) = cache.entries.iter_mut().find(|e| &e.key == key) {
            let total = entry.projected.chunks.len();
            if entry.visible_chunks < total {
                let prev_max = f32::from(scroll.max_offset().y).abs();
                let prev_off = f32::from(scroll.offset().y);
                entry.visible_chunks = (entry.visible_chunks + SUBAGENT_PAGE_TURNS).min(total);
                entry.pending_anchor = Some((prev_max, prev_off));
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if changed {
        pane.update(cx, |_, cx| cx.notify());
    }
}
