//! The foldable list of a turn's subagents under its reply.

use std::collections::HashSet;

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};
use sage_ui_model::{SubagentOrigin, SubagentUiState, TranscriptSubagent, transcript_subagents};

use super::ChatPane;
use super::display_prefs::{default_tool_group_expanded, resolve_disclosure, toggle_disclosure};
use super::format::{format_work_duration, turn_work_bounds};
use super::subagent_row::{SubagentRowProps, is_follow_up, render_subagent_row};
use super::turn_items::TurnRenderCtx;
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

pub(super) fn is_grouped_subagent_item(item: &ItemProjection) -> bool {
    match &item.content {
        ItemContent::Collaboration { .. } => true,
        ItemContent::ToolCall {
            presentation:
                ToolPresentation::Subagent {
                    label,
                    activity_id,
                    origin,
                    ..
                },
            ..
        } => {
            let child = activity_id.as_ref().map(|id| id.as_str());
            let never_started = *origin == SubagentPresentationOrigin::SageRun
                && SubagentUiState::of_sage_run_call(child, item) == SubagentUiState::NotStarted;
            !never_started && !is_follow_up(label.as_str())
        }
        _ => false,
    }
}

pub(super) fn turn_subagents(items: &[ItemProjection]) -> Vec<TranscriptSubagent> {
    let mut subagents = transcript_subagents([items], HashSet::new());
    subagents.retain(|subagent| !is_follow_up(&subagent.label));
    subagents
}

pub(super) fn render_turn_subagents(
    pane_ref: &ChatPane,
    turn_id: &str,
    ctx: &TurnRenderCtx<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let subagents = turn_subagents(ctx.turn_items);
    if subagents.is_empty() {
        return None;
    }
    let slot_tag = pane_ref.slot.tag();
    let known = &pane_ref.subagent_ctx;
    let mut rows: Vec<_> = subagents
        .iter()
        .map(|subagent| {
            let child_id = subagent.child_thread_id.as_deref();
            let (input, summary) = texts(ctx.turn_items, &subagent.item_id);
            let (identity, summary) = match subagent.origin {
                SubagentOrigin::SageRun => (
                    known.resolve_sagerun_item_identity(child_id, input, &subagent.label),
                    "",
                ),
                SubagentOrigin::Native => {
                    let identity = known.resolve_native(
                        &subagent.session_id,
                        ctx.harness_id,
                        subagent.model.as_deref(),
                        subagent.effort.as_deref(),
                    );
                    (identity, summary)
                }
            };
            let (start, end) = turn_work_bounds(
                subagent.created_at,
                subagent.terminal_at,
                subagent.updated_at,
            );
            let row = SubagentRowProps {
                id: format!("sub-tool-{slot_tag}-{}", subagent.item_id),
                parent_chat_id: ctx.chat_id,
                item_id: &subagent.item_id,
                child_thread_id: child_id,
                role_label: subagent.label.as_str().into(),
                summary,
                identity,
                ui_state: subagent.state,
                state_reason: None,
                stalled: false,
                duration_tag: format_work_duration(start, end),
                is_followup: false,
                workspace_mode: None,
                access_mode: None,
                has_stop_column: false,
            };
            match child_id.and_then(|id| known.find_delegated(id)) {
                Some(view) => row.with_delegated(view),
                None => row,
            }
        })
        .collect();
    let has_stop_column = rows.iter().any(SubagentRowProps::can_stop);
    for row in &mut rows {
        row.has_stop_column = has_stop_column;
    }

    let has = |wanted: fn(SubagentUiState) -> bool| rows.iter().any(|row| wanted(row.ui_state));
    let key = format!("{slot_tag}-{turn_id}-subagents");
    let default_open =
        default_tool_group_expanded(ctx.transcript_display, has(SubagentUiState::is_active));
    let asks_to_start = has(|state| state == SubagentUiState::WaitingSpawnApproval);
    let open =
        asks_to_start || resolve_disclosure(&pane_ref.tool_group_overrides, &key, default_open);
    let done = rows
        .iter()
        .filter(|row| row.ui_state == SubagentUiState::Completed)
        .count();
    let count = match rows.len() {
        1 => "1 subagent".to_owned(),
        count => format!("{count} subagents"),
    };
    let progress = if done == rows.len() {
        "· All done".to_owned()
    } else {
        format!("· {done} of {} done", rows.len())
    };
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let selector = format!("subagents-{slot_tag}-{turn_id}");
    let (hover, focus, toggle_pane) = (palette.row_hover, palette.accent, pane.clone());
    let header = h_flex()
        .id(SharedString::from(key.clone()))
        .debug_selector(move || selector)
        .h(px(28.0))
        .px(px(6.0))
        .gap(px(8.0))
        .self_start()
        .rounded(px(6.0))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .tab_index(0)
        .show_when_reached()
        .hover(move |header| header.bg(hover))
        .focus_visible(move |header| header.border_color(focus))
        .role(Role::Button)
        .aria_label(format!("{count} {progress}"))
        .aria_expanded(open)
        .text_size(px(12.5))
        .on_click(move |_, _, cx| {
            toggle_pane.update(cx, |pane, cx| {
                toggle_disclosure(&mut pane.tool_group_overrides, &key, default_open);
                cx.notify();
            });
        })
        .child(
            Icon::new(chevron)
                .size(px(12.0))
                .text_color(palette.text_muted),
        )
        .child(
            h_flex()
                .font_medium()
                .text_color(palette.text_primary)
                .child(count),
        )
        .child(h_flex().text_color(palette.text_muted).child(progress));
    let list = open.then(|| {
        v_flex()
            .ml(px(12.0))
            .pl(px(8.0))
            .border_l_1()
            .border_color(palette.hairline_strong)
            .children(
                rows.iter()
                    .map(|row| render_subagent_row(row, known, &pane_ref.state, palette)),
            )
    });
    Some(
        v_flex()
            .w_full()
            .min_w_0()
            .child(header)
            .children(list)
            .into_any_element(),
    )
}

fn texts<'a>(items: &'a [ItemProjection], item_id: &str) -> (Option<&'a str>, &'a str) {
    let item = items.iter().find(|item| item.id.as_str() == item_id);
    match item.map(|item| &item.content) {
        Some(ItemContent::Collaboration { summary, .. }) => (None, summary.as_str()),
        Some(ItemContent::ToolCall {
            input_summary,
            output_summary,
            ..
        }) => {
            let input = input_summary.as_ref().map(|text| text.as_str());
            let output = output_summary.as_ref().map(|text| text.as_str());
            (input, output.or(input).unwrap_or_default())
        }
        _ => (None, ""),
    }
}
