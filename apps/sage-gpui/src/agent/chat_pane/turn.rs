//! Turn rendering: prompts, plan, live thought, tool rollups, working items, and final answer.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection};
use sage_ui_model::{ToolRollupView, TurnViewModel};

use super::super::{render_failure_banner, render_plan_card};
use super::ChatPane;
use super::approval::render_approval_card;
use super::cards::{render_file_edits_card, render_tool_item};
use super::items::{
    FindHighlight, render_assistant_markdown, render_info_pill, render_user_bubble,
    render_working_markdown,
};
use crate::mermaid::{has_mermaid_blocks, render_markdown_with_mermaid, split_mermaid_blocks};
use crate::theme::SagePalette;

pub(super) fn render_turn(
    pane_ref: &ChatPane,
    vm: &TurnViewModel,
    turn: &TurnProjection,
    base_item_idx: usize,
    active_item_idx: Option<usize>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let slot_tag = pane_ref.slot.tag();
    let by_id: HashMap<&str, (usize, &ItemProjection)> = turn
        .items
        .as_slice()
        .iter()
        .enumerate()
        .map(|(i, item)| (item.id.as_str(), (base_item_idx + i, item)))
        .collect();
    let rolled: HashSet<&str> = vm
        .tool_rollups
        .iter()
        .flat_map(|r| r.item_ids.iter().map(|id| id.as_str()))
        .collect();
    let mut col = v_flex().gap(px(14.0)).w_full();

    for pid in &vm.prompt_item_ids {
        if let Some(&(idx, item)) = by_id.get(pid.as_str())
            && let ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } = &item.content
            && !text.as_str().is_empty()
        {
            let hl = pane_ref.highlight_for(idx, active_item_idx);
            col = col.child(render_user_bubble(
                format!("copy-u-{slot_tag}-{}", pid.as_str()),
                text.as_str().to_owned(),
                hl,
                pane_ref.state.clone(),
                palette,
            ));
        }
    }
    if let Some(plan_id) = &vm.plan_item_id
        && let Some(&(_, item)) = by_id.get(plan_id.as_str())
        && let ItemContent::Plan { entries } = &item.content
    {
        col = col.child(render_plan_card(entries.as_slice(), palette));
    }
    if let Some(tid) = &vm.live_thought_id
        && let Some(&(_, item)) = by_id.get(tid.as_str())
        && let ItemContent::ThoughtSummary { summary } = &item.content
    {
        col = col.child(render_thought(
            pane_ref,
            tid.as_str(),
            summary.as_str(),
            vm.running,
            palette,
            pane,
        ));
    }
    for (idx, rollup) in vm.tool_rollups.iter().enumerate() {
        let key = format!("{slot_tag}-{}-r{idx}", turn.id.as_str());
        col = col.child(render_rollup(pane_ref, &key, rollup, &by_id, palette, pane));
    }
    for wid in &vm.working_item_ids {
        if !rolled.contains(wid.as_str())
            && vm.live_thought_id.as_ref() != Some(wid)
            && vm.final_answer_id.as_ref() != Some(wid)
            && let Some(&(idx, item)) = by_id.get(wid.as_str())
        {
            let hl = pane_ref.highlight_for(idx, active_item_idx);
            col = col.child(render_working_item(pane_ref, item, hl, palette, pane));
        }
    }
    if let Some(aid) = &vm.final_answer_id
        && let Some(&(idx, item)) = by_id.get(aid.as_str())
        && let ItemContent::Text { text, .. } = &item.content
    {
        let hl = pane_ref.highlight_for(idx, active_item_idx);
        col = col.child(render_md(
            pane_ref,
            aid.as_str(),
            text.as_str(),
            hl,
            true,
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
        col = col.child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .text_size(px(12.5))
                .text_color(palette.text_secondary)
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(13.0))
                        .text_color(palette.accent),
                )
                .child("Working…"),
        );
    }
    col
}

fn render_thought(
    pane_ref: &ChatPane,
    item_id: &str,
    summary: &str,
    live: bool,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let key = format!("{}-t-{item_id}", pane_ref.slot.tag());
    let open = pane_ref.expanded_thoughts.contains(&key);
    let label = if live {
        "Thinking…"
    } else {
        "Thought summary"
    };
    let header = disclosure_header(key, label, open, false, palette, pane.clone(), |this, k| {
        if !this.expanded_thoughts.remove(k) {
            this.expanded_thoughts.insert(k.to_owned());
        }
    });
    v_flex()
        .gap(px(4.0))
        .child(header)
        .when(open, |d| {
            d.child(
                div()
                    .pl(px(10.0))
                    .border_l_2()
                    .border_color(palette.hairline_strong)
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(summary.to_owned()),
            )
        })
        .into_any_element()
}

fn render_rollup(
    pane_ref: &ChatPane,
    key: &str,
    rollup: &ToolRollupView,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let open = pane_ref.expanded_rollups.contains(key);
    let count = rollup.item_ids.len();
    let label = format!(
        "Worked · {count} {}",
        if count == 1 { "step" } else { "steps" }
    );
    let header = disclosure_header(
        key.to_owned(),
        label,
        open,
        rollup.live,
        palette,
        pane.clone(),
        |this, k| {
            if !this.expanded_rollups.remove(k) {
                this.expanded_rollups.insert(k.to_owned());
            }
        },
    );
    let mut box_el = v_flex().gap(px(6.0)).child(header);
    if open {
        let mut inner = v_flex().gap(px(6.0));
        for id in &rollup.item_ids {
            if let Some(&(_, item)) = by_id.get(id.as_str())
                && let ItemContent::ToolCall { presentation, .. } = &item.content
            {
                inner = inner.child(render_tool_item(presentation, item.tool_state, palette));
            }
        }
        box_el = box_el.child(inner);
    }
    box_el.into_any_element()
}

fn disclosure_header(
    key: String,
    label: impl Into<SharedString>,
    open: bool,
    live_dot: bool,
    palette: &SagePalette,
    ent: Entity<ChatPane>,
    toggle: impl Fn(&mut ChatPane, &str) + 'static,
) -> AnyElement {
    let tkey = key.clone();
    let chev = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    h_flex()
        .id(SharedString::from(key))
        .h(px(24.0))
        .gap(px(6.0))
        .items_center()
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            ent.update(cx, |this, cx| {
                toggle(this, &tkey);
                cx.notify();
            });
        })
        .when(live_dot, |d| {
            d.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
        })
        .child(
            div()
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(label.into()),
        )
        .child(
            Icon::new(chev)
                .size(px(11.0))
                .text_color(palette.text_muted),
        )
        .into_any_element()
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
        ItemContent::ThoughtSummary { summary } => render_thought(
            pane_ref,
            item.id.as_str(),
            summary.as_str(),
            false,
            palette,
            pane,
        ),
        ItemContent::ToolCall { presentation, .. } => {
            render_tool_item(presentation, item.tool_state, palette)
        }
        ItemContent::PermissionRequest { .. } => render_approval_card(
            item,
            slot_tag,
            &pane_ref.approval_focus,
            &pane_ref.approval_input,
            &pane_ref.state,
            palette,
        ),
        ItemContent::FileChangeDiff { changes, truncated } => render_file_edits_card(
            changes.as_slice(),
            *truncated,
            slot_tag,
            item.id.as_str(),
            &pane_ref.state,
            palette,
        ),
        ItemContent::Text { text, .. } => render_md(
            pane_ref,
            item.id.as_str(),
            text.as_str(),
            hl,
            false,
            palette,
        ),
        ItemContent::Error { message, .. } => {
            render_failure_banner(message.as_str(), None, palette).into_any_element()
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

fn render_md(
    pane: &ChatPane,
    id: &str,
    text: &str,
    hl: FindHighlight,
    is_final: bool,
    p: &SagePalette,
) -> AnyElement {
    let tag = pane.slot.tag();
    if text.contains("```") {
        let segs = split_mermaid_blocks(text);
        if has_mermaid_blocks(&segs) {
            let pre = if is_final { "md" } else { "wmd" };
            let copy = is_final.then(|| text.to_owned());
            let id_pre = format!("{pre}-{tag}-{id}");
            let h = (hl.is_match, hl.is_active);
            return render_markdown_with_mermaid(&id_pre, segs, copy, h, pane.state.clone(), p);
        }
    }
    if is_final {
        render_assistant_markdown(tag, id, text.to_owned(), hl, pane.state.clone(), p)
    } else {
        render_working_markdown(tag, id, text.to_owned(), hl, p)
    }
}
