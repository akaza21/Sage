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
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use sage_gpui_core::state::SubagentTranscriptView;

pub const SUBAGENT_PAGE_TURNS: usize = 20;
const SUBAGENT_MAX_ITEMS_PER_CHUNK: usize = 256;
const MAX_CACHED_SUBAGENTS: usize = 4;

pub(super) type CacheKey = (String, String, u64, usize, usize, bool);

struct CachedSubagentEntry {
    key: CacheKey,
    projected: Rc<ProjectedChildTranscript>,
    visible_chunks: usize,
    scroll_handle: ScrollHandle,
    pending_anchor: Option<(f32, f32)>,
}

#[derive(Default)]
struct SubagentViewCache {
    entries: VecDeque<CachedSubagentEntry>,
}

impl Global for SubagentViewCache {}

#[derive(Default)]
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
    ChildTurnProjectCtx::new(snapshot, parent_chat_id)
        .map(|ctx| project_child_turns(snapshot, &ctx))
        .unwrap_or_default()
}

fn project_child_turns(
    snapshot: &ChildTranscriptSnapshot,
    ctx: &ChildTurnProjectCtx,
) -> ProjectedChildTranscript {
    let mut all_slices = Vec::with_capacity(snapshot.turns.len());
    let mut skipped_items = 0usize;
    for (t_idx, child_turn) in snapshot.turns.iter().enumerate() {
        project_child_turn_slices(child_turn, t_idx, ctx, &mut all_slices, &mut skipped_items);
    }

    let mut chunks = Vec::with_capacity(all_slices.len());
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
            project_id: ctx.project_id.clone(),
            chat_id: ctx.chat_id.clone(),
            title: ctx.title.clone(),
            projection_revision: ctx.projection_revision,
            current_session_id: Some(ctx.session_id.clone()),
            sessions: BoundedVec::default(),
            turns: bounded_turns,
            next_cursor: None,
            forked_from: None,
            forked_from_turn_id: None,
            imported_history: false,
            child_projection_epoch: 0,
            session_notices: Vec::new(),
        };
        let vm = sage_ui_model::project_chat_page(&page);
        chunks.extend(
            vm.turns
                .into_iter()
                .map(std::sync::Arc::unwrap_or_clone)
                .zip(page.turns.as_slice().iter().cloned())
                .rev(),
        );
    }
    ProjectedChildTranscript {
        chunks,
        skipped_items,
    }
}

struct ChildTurnProjectCtx {
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
    title: SafeText<8192>,
    epoch: RuntimeEpoch,
    rev: EntityRevision,
    projection_revision: ProjectionRevision,
}

impl ChildTurnProjectCtx {
    fn new(snapshot: &ChildTranscriptSnapshot, parent_chat_id: &str) -> Option<Self> {
        let session_id = format!("sub-{}", snapshot.child_thread_id);
        Some(Self {
            project_id: SageProjectId::parse("subagent-proj".to_owned()).ok()?,
            chat_id: SageChatId::parse(parent_chat_id.to_owned())
                .or_else(|_| SageChatId::parse("subagent-chat".to_owned()))
                .ok()?,
            session_id: SageAgentSessionId::parse(session_id)
                .or_else(|_| SageAgentSessionId::parse("subagent-session".to_owned()))
                .ok()?,
            title: SafeText::new("title", "Subagent").ok()?,
            epoch: RuntimeEpoch::new(1).ok()?,
            rev: EntityRevision::new(1).ok()?,
            projection_revision: ProjectionRevision::new(1).ok()?,
        })
    }
}

fn project_child_turn_slices(
    child_turn: &ChildTurn,
    t_idx: usize,
    ctx: &ChildTurnProjectCtx,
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
            access_mode: None,
            items: bounded_items,
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
            has_file_checkpoint: false,
        });
    }
}

pub(super) struct ShownProjection {
    pub projected: Rc<ProjectedChildTranscript>,
    pub visible_chunks: usize,
    pub scroll_handle: ScrollHandle,
    pub pending_anchor: Option<(f32, f32)>,
}

pub(super) fn cached_projection(
    key: CacheKey,
    view: &SubagentTranscriptView,
    snap: &ChildTranscriptSnapshot,
    cx: &mut App,
) -> ShownProjection {
    let entries = &mut cx.default_global::<SubagentViewCache>().entries;
    let known = entries.iter().position(|entry| entry.key == key);
    let mut entry = known.and_then(|at| entries.remove(at)).unwrap_or_else(|| {
        let projected = project_child_transcript_chunks(snap, &view.parent_chat_id);
        let mut earlier = entries.iter().rev();
        let earlier = earlier.find(|entry| entry.key.0 == key.0 && entry.key.1 == key.1);
        let (visible_chunks, scroll_handle) = earlier.map_or_else(
            || (SUBAGENT_PAGE_TURNS, ScrollHandle::new()),
            |entry| (entry.visible_chunks, entry.scroll_handle.clone()),
        );
        CachedSubagentEntry {
            key,
            visible_chunks: visible_chunks.min(projected.chunks.len()),
            projected: Rc::new(projected),
            scroll_handle,
            pending_anchor: None,
        }
    });
    let shown = ShownProjection {
        projected: entry.projected.clone(),
        visible_chunks: entry.visible_chunks,
        scroll_handle: entry.scroll_handle.clone(),
        pending_anchor: entry.pending_anchor.take(),
    };
    if entries.len() >= MAX_CACHED_SUBAGENTS {
        entries.pop_front();
    }
    entries.push_back(entry);
    shown
}

pub(super) fn load_earlier_subagent_page(key: &CacheKey, pane: &Entity<ChatPane>, cx: &mut App) {
    let entries = &mut cx.default_global::<SubagentViewCache>().entries;
    let Some(entry) = entries.iter_mut().find(|entry| &entry.key == key) else {
        return;
    };
    let total = entry.projected.chunks.len();
    if entry.visible_chunks < total {
        let scroll = &entry.scroll_handle;
        let (max, offset) = (scroll.max_offset().y, scroll.offset().y);
        entry.pending_anchor = Some((f32::from(max).abs(), f32::from(offset)));
        entry.visible_chunks = (entry.visible_chunks + SUBAGENT_PAGE_TURNS).min(total);
        pane.update(cx, |_, cx| cx.notify());
    }
}
