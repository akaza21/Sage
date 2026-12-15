//! Read-only Subagent transcript view (`F2`).
//!
//! Subagent navigation lives in the pane header breadcrumb (`header_breadcrumb.rs`); the body
//! renders subagent turns through the exact same `render_turn` pipeline as a normal chat
//! (read-only, no composer, no in-body breadcrumb block or footer bar).

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::codex_protocol::{ChildTranscriptSnapshot, ChildTurn};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageItemId,
    SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    AcpChatPage, ItemOrigin, ItemProjection, TurnProjection, project_child_item_content,
};
use sage_ui_model::{ChatViewModelCache, TurnViewModel};

use super::ChatPane;
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use crate::state::SubagentTranscriptView;
use crate::theme::SagePalette;

fn parse_turn_state(raw: &str) -> TurnState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "failed" | "error" => TurnState::Failed,
        "cancelled" | "canceled" => TurnState::Cancelled,
        "interrupted" => TurnState::Interrupted,
        "running" | "in_progress" | "inprogress" => TurnState::Running,
        _ => TurnState::Completed,
    }
}

fn project_child_turns(
    snapshot: &ChildTranscriptSnapshot,
    parent_chat_id: &str,
) -> Vec<(TurnViewModel, TurnProjection)> {
    let Ok(project_id) = SageProjectId::parse("subagent-proj".to_owned()) else {
        return Vec::new();
    };
    let chat_id = SageChatId::parse(parent_chat_id.to_owned())
        .or_else(|_| SageChatId::parse("subagent-chat".to_owned()))
        .ok();
    let Some(chat_id) = chat_id else {
        return Vec::new();
    };
    let session_id = SageAgentSessionId::parse(format!("sub-{}", snapshot.child_thread_id))
        .or_else(|_| SageAgentSessionId::parse("subagent-session".to_owned()))
        .ok();
    let Some(session_id) = session_id else {
        return Vec::new();
    };
    let Ok(epoch) = RuntimeEpoch::new(1) else {
        return Vec::new();
    };
    let Ok(rev) = EntityRevision::new(1) else {
        return Vec::new();
    };

    let mut turns = Vec::with_capacity(snapshot.turns.len());
    for (t_idx, child_turn) in snapshot.turns.iter().enumerate() {
        if let Some(proj) = project_one_turn(
            child_turn,
            t_idx,
            &project_id,
            &chat_id,
            &session_id,
            epoch,
            rev,
        ) {
            turns.push(proj);
        }
    }
    if turns.is_empty() {
        return Vec::new();
    }
    // `AcpChatPage.turns` is ordered newest-first for `ChatViewModelCache::apply_page`.
    let newest_first: Vec<TurnProjection> = turns.into_iter().rev().collect();
    let Ok(bounded_turns) = BoundedVec::new("turns", newest_first) else {
        return Vec::new();
    };
    let Ok(title) = SafeText::new("title", "Subagent") else {
        return Vec::new();
    };
    let Ok(projection_revision) = sage_acp_protocol::contract::ProjectionRevision::new(1) else {
        return Vec::new();
    };
    let page = AcpChatPage {
        session_config: None,
        restored_session_config: None,
        session_config_notice: None,
        goal: sage_acp_core::GoalState::Unsupported,
        usage: false,
        session_surface: None,
        project_id,
        chat_id,
        title,
        projection_revision,
        current_session_id: Some(session_id),
        sessions: BoundedVec::default(),
        turns: bounded_turns,
        next_cursor: None,
        forked_from: None,
        forked_from_turn_id: None,
        imported_history: false,
        child_projection_epoch: 0,
        session_notices: Vec::new(),
    };
    let mut cache = ChatViewModelCache::new();
    let vm = cache.apply_page(&page).clone();
    vm.turns
        .into_iter()
        .zip(page.turns.as_slice().iter().cloned())
        .rev()
        .collect()
}

fn project_one_turn(
    child_turn: &ChildTurn,
    t_idx: usize,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    session_id: &SageAgentSessionId,
    epoch: RuntimeEpoch,
    rev: EntityRevision,
) -> Option<TurnProjection> {
    let tid = SageTurnId::parse(format!("sub-turn-{t_idx}-{}", child_turn.id))
        .or_else(|_| SageTurnId::parse(format!("sub-turn-{t_idx}")))
        .ok()?;
    let mut items = Vec::with_capacity(child_turn.items.len());
    for (i_idx, child_item) in child_turn.items.iter().enumerate() {
        let Ok(content) = project_child_item_content(child_item) else {
            continue;
        };
        let Ok(item_id) = SageItemId::parse(format!("sub-item-{t_idx}-{i_idx}-{}", child_item.id))
            .or_else(|_| SageItemId::parse(format!("sub-item-{t_idx}-{i_idx}")))
        else {
            continue;
        };
        items.push(ItemProjection {
            id: item_id,
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            turn_id: tid.clone(),
            runtime_epoch: epoch,
            ordinal: i_idx as u64,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: child_item.lifecycle,
            revision: rev,
            created_at: 0,
            updated_at: 0,
            terminal_at: child_item.lifecycle.is_terminal().then_some(0),
            tool_state: child_item.tool_state,
            content,
        });
    }
    let bounded_items = BoundedVec::new("items", items).ok()?;
    let state = parse_turn_state(&child_turn.status);
    Some(TurnProjection {
        id: tid,
        session_id: session_id.clone(),
        runtime_epoch: epoch,
        ordinal: (t_idx + 1) as u64,
        state,
        revision: rev,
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
    })
}

/// Renders the full read-only subagent conversation transcript inside `ChatPane` (`F2`),
/// using the exact same `render_turn` pipeline as a normal chat (no composer, no in-body chrome).
pub(super) fn render_subagent_transcript_view(
    pane_ref: &ChatPane,
    view: &SubagentTranscriptView,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    cx: &gpui::App,
) -> AnyElement {
    let state_snap = pane_ref.state.read(cx);
    let harness_display_name = view
        .harness_id
        .as_deref()
        .and_then(|hid| state_snap.harnesses.iter().find(|h| h.id == hid))
        .map(|h| h.name.clone());
    let transcript_display = state_snap.transcript_display;

    let mut body = v_flex()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .py(px(20.0))
        .gap(px(20.0));

    if view.loading {
        body = body.child(
            h_flex()
                .gap(px(8.0))
                .py(px(20.0))
                .items_center()
                .text_size(px(13.0))
                .text_color(palette.text_muted)
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(14.0))
                        .text_color(palette.accent),
                )
                .child("Loading subagent transcript…"),
        );
    } else if let Some(err) = view.error.as_deref() {
        body = body.child(
            div()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(err.to_owned()),
        );
    } else if let Some(snap) = view.snapshot.as_ref() {
        let turns = project_child_turns(snap, &view.parent_chat_id);
        if turns.is_empty() {
            body = body.child(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child("This subagent has no recorded turns yet."),
            );
        } else {
            let total = turns.len();
            let mut base_item_idx = 0usize;
            for (idx, (vm, proj)) in turns.iter().enumerate() {
                body = body.child(render_turn(
                    pane_ref,
                    vm,
                    proj,
                    &TurnRenderCtx {
                        chat_id: Some(view.parent_chat_id.as_str()),
                        harness_id: view.harness_id.as_deref(),
                        harness_brand: view.brand,
                        harness_display_name: harness_display_name.as_deref(),
                        chat_running: false,
                        is_latest_turn: idx + 1 == total,
                        read_only: true,
                        base_item_idx,
                        active_find: None,
                        find_query: None,
                        shimmer_phase: 0.0,
                        transcript_display,
                        viewed_images: &[],
                        resolved_images: &[],
                        resolved_attachments: &[],
                        resolved_attachment_names: &[],
                        turn_items: proj.items.as_slice(),
                    },
                    palette,
                    pane,
                ));
                base_item_idx += proj.items.as_slice().len();
            }
        }
        if snap.retention_limited {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Earlier subagent turns were trimmed to stay within retention bounds."),
            );
        }
    }

    v_flex()
        .id("subagent-transcript-scroll")
        .debug_selector(|| "subagent-transcript-scroll".into())
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .child(body)
        .into_any_element()
}
