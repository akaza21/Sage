//! Turn rendering: right-aligned user bubbles, inline Plan Artifact cards, timed Thoughts,
//! grouped collapsible tool rollups (`Worked for Xs`), flat shell rows, and final prose.

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Entity, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::super::{PlanCardProps, render_failure_banner, render_plan_card};
use super::ChatPane;
use super::approval::render_resolved_permission_pill;
use super::cards::render_tool_item;
use super::file_edits::{FileEditsProps, render_file_edits_card};
use super::format::{collect_turn_file_changes, format_work_duration};
use super::items::{
    AssistantMdProps, FindHighlight, UserBubbleProps, render_assistant_markdown, render_info_pill,
    render_user_bubble, render_working_markdown,
};
use super::rollup::{render_rollup, render_thought};
use crate::mermaid::{has_mermaid_blocks, render_markdown_with_mermaid, split_mermaid_blocks};
use crate::theme::SagePalette;

pub(super) struct TurnRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub base_item_idx: usize,
    pub active_item_idx: Option<usize>,
}

pub(super) fn render_turn(
    pane_ref: &ChatPane,
    vm: &TurnViewModel,
    turn: &TurnProjection,
    ctx: &TurnRenderCtx<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let slot_tag = pane_ref.slot.tag();
    let by_id: HashMap<&str, (usize, &ItemProjection)> = turn
        .items
        .as_slice()
        .iter()
        .enumerate()
        .map(|(i, item)| (item.id.as_str(), (ctx.base_item_idx + i, item)))
        .collect();
    let rolled: HashSet<&str> = vm
        .tool_rollups
        .iter()
        .flat_map(|r| r.item_ids.iter().map(|id| id.as_str()))
        .collect();
    let mut col = v_flex().gap(px(14.0)).w_full();
    let mut first_prompt_text: Option<&str> = None;

    for pid in &vm.prompt_item_ids {
        if let Some(&(idx, item)) = by_id.get(pid.as_str())
            && let ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } = &item.content
            && !text.as_str().is_empty()
        {
            if first_prompt_text.is_none() {
                first_prompt_text = Some(text.as_str());
            }
            let hl = pane_ref.highlight_for(idx, ctx.active_item_idx);
            let exp_key = format!("{slot_tag}-p-{}", pid.as_str());
            col = col.child(render_user_bubble(
                &UserBubbleProps {
                    slot_tag,
                    item_id: pid.as_str(),
                    text: text.as_str(),
                    created_at: item.created_at,
                    expanded: pane_ref.expanded_prompts.contains(&exp_key),
                    chat_id: ctx.chat_id,
                    can_retry: !ctx.chat_running && vm.terminal,
                    hl,
                },
                pane,
                pane_ref.state.clone(),
                palette,
            ));
        }
    }
    if let Some(plan_id) = &vm.plan_item_id
        && let Some(&(_, item)) = by_id.get(plan_id.as_str())
        && let ItemContent::Plan { entries } = &item.content
    {
        col = col.child(render_plan_card(
            &PlanCardProps {
                entries: entries.as_slice(),
                slot_tag,
                item_id: plan_id.as_str(),
                chat_id: ctx.chat_id,
                can_proceed: ctx.is_latest_turn && !ctx.chat_running,
            },
            &pane_ref.state,
            palette,
        ));
    }
    if let Some(tid) = &vm.live_thought_id
        && let Some(&(_, item)) = by_id.get(tid.as_str())
        && let ItemContent::ThoughtSummary { summary } = &item.content
    {
        col = col.child(render_thought(
            pane_ref,
            item,
            summary.as_str(),
            vm.running,
            palette,
            pane,
        ));
    }
    for (idx, rollup) in vm.tool_rollups.iter().enumerate() {
        let key = format!("{slot_tag}-{}-r{idx}", turn.id.as_str());
        col = col.child(render_rollup(
            pane_ref, &key, rollup, turn, &by_id, palette, pane,
        ));
    }
    for wid in &vm.working_item_ids {
        if !rolled.contains(wid.as_str())
            && vm.live_thought_id.as_ref() != Some(wid)
            && vm.final_answer_id.as_ref() != Some(wid)
            && let Some(&(idx, item)) = by_id.get(wid.as_str())
        {
            let hl = pane_ref.highlight_for(idx, ctx.active_item_idx);
            col = col.child(render_working_item(pane_ref, item, hl, palette, pane));
        }
    }
    if let Some(aid) = &vm.final_answer_id
        && let Some(&(idx, item)) = by_id.get(aid.as_str())
        && let ItemContent::Text { text, .. } = &item.content
    {
        let hl = pane_ref.highlight_for(idx, ctx.active_item_idx);
        let retry_prompt = (!ctx.chat_running && vm.terminal)
            .then_some(first_prompt_text)
            .flatten();
        col = col.child(render_final_md(
            pane_ref,
            &AssistantMdProps {
                slot_tag,
                item_id: aid.as_str(),
                text: text.as_str(),
                completed_at: item.terminal_at.unwrap_or(item.updated_at),
                retry_prompt,
                chat_id: ctx.chat_id,
                hl,
            },
            palette,
        ));
    }
    let (file_changes, changes_truncated) = collect_turn_file_changes(turn.items.as_slice());
    if !file_changes.is_empty() {
        let diff_key = format!("{slot_tag}-diff-{}", turn.id.as_str());
        let expanded = pane_ref.expanded_diffs.contains(&diff_key);
        col = col.child(render_file_edits_card(
            &FileEditsProps {
                changes: &file_changes,
                truncated: changes_truncated,
                expanded,
                slot_tag,
                item_id: turn.id.as_str(),
            },
            pane,
            &pane_ref.state,
            palette,
        ));
    }
    if vm.failed || vm.failure_item_id.is_some() {
        let msg = vm
            .failure_item_id
            .as_ref()
            .and_then(|id| by_id.get(id.as_str()))
            .and_then(|&(_, i)| match &i.content {
                ItemContent::Error { message, .. } => Some(message.as_str().to_owned()),
                _ => None,
            })
            .or_else(|| {
                turn.terminal_reason
                    .as_ref()
                    .and_then(|r| r.message.clone())
            })
            .unwrap_or_else(|| "Turn failed.".into());
        let hint = turn
            .terminal_reason
            .as_ref()
            .and_then(|r| r.remediation.as_deref());
        col = col.child(render_failure_banner(&msg, hint, palette));
    } else if vm.running && vm.final_answer_id.is_none() {
        let working_text = format_work_duration(turn.created_at, sage_core::time::now_millis())
            .map_or_else(|| "Working…".to_owned(), |dur| format!("Working for {dur}"));
        col = col.child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .text_size(px(13.0))
                .text_color(palette.text_muted)
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(13.0))
                        .text_color(palette.accent),
                )
                .child(working_text),
        );
    }
    col
}

fn render_working_item(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    hl: FindHighlight,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    match &item.content {
        ItemContent::ThoughtSummary { summary } => {
            render_thought(pane_ref, item, summary.as_str(), false, palette, pane)
        }
        ItemContent::ToolCall { presentation, .. } => {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_open = pane_ref.expanded_shells.contains(&sh_key);
            render_tool_item(
                slot_tag,
                item.id.as_str(),
                presentation,
                item.tool_state,
                sh_open,
                pane,
                palette,
            )
        }
        ItemContent::PermissionRequest { state, .. } => {
            if matches!(
                state,
                ServerRequestState::Received | ServerRequestState::Asked
            ) {
                div().into_any_element()
            } else {
                render_resolved_permission_pill(item, palette)
            }
        }
        ItemContent::Text { text, .. } => {
            render_working_md(pane_ref, item.id.as_str(), text.as_str(), hl, palette)
        }
        ItemContent::Error { message, .. } => {
            render_info_pill(message.as_str().to_owned(), palette)
        }
        ItemContent::ExtensionMessage { label, text, .. } => {
            render_info_pill(format!("{}: {}", label.as_str(), text.as_str()), palette)
        }
        ItemContent::Collaboration { label, summary, .. } => render_info_pill(
            format!("{} — {}", label.as_str(), summary.as_str()),
            palette,
        ),
        _ => div().into_any_element(),
    }
}

fn render_final_md(pane: &ChatPane, props: &AssistantMdProps<'_>, p: &SagePalette) -> AnyElement {
    if props.text.contains("```") || props.text.contains("<svg") {
        let segs = split_mermaid_blocks(props.text);
        if has_mermaid_blocks(&segs) {
            let id_pre = format!("md-{}-{}", props.slot_tag, props.item_id);
            let h = (props.hl.is_match, props.hl.is_active);
            return render_markdown_with_mermaid(
                &id_pre,
                segs,
                Some(props.text.to_owned()),
                h,
                pane.state.clone(),
                p,
            );
        }
    }
    render_assistant_markdown(props, pane.state.clone(), p)
}

fn render_working_md(
    pane: &ChatPane,
    id: &str,
    text: &str,
    hl: FindHighlight,
    p: &SagePalette,
) -> AnyElement {
    let tag = pane.slot.tag();
    if text.contains("```") || text.contains("<svg") {
        let segs = split_mermaid_blocks(text);
        if has_mermaid_blocks(&segs) {
            let id_pre = format!("wmd-{tag}-{id}");
            let h = (hl.is_match, hl.is_active);
            return render_markdown_with_mermaid(&id_pre, segs, None, h, pane.state.clone(), p);
        }
    }
    render_working_markdown(tag, id, text.to_owned(), hl, p)
}
