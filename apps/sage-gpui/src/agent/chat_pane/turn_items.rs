//! Individual working item renderer, compact Plan-in-Overview bar, and Mermaid-aware Markdown
//! dispatch extracted from `turn.rs`.

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, FontWeight, Image, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, div, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::HarnessBrand;

use super::ChatPane;
use super::approval::render_resolved_permission_pill;
use super::cards::{ToolItemProps, render_tool_item};
use super::format::format_work_duration;
use super::images_strip::CollectedImage;
use super::items::{
    AssistantMdProps, FindHighlight, render_assistant_footer, render_assistant_markdown,
    render_info_pill, render_working_markdown,
};
use super::rollup::render_thought;
use super::subagent_view::{SubagentRowProps, render_subagent_row};
use crate::mermaid::{has_mermaid_blocks, render_markdown_with_mermaid, split_mermaid_blocks};
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct TurnRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub base_item_idx: usize,
    pub active_item_idx: Option<usize>,
    pub shimmer_phase: f32,
    pub viewed_images: &'a [CollectedImage],
    pub resolved_images: &'a [Option<Arc<Image>>],
}

pub(super) fn render_compact_plan_proceed(
    slot_tag: &str,
    plan_id: &str,
    chat_id: &str,
    done: usize,
    total: usize,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let ov_st = state.clone();
    let go_st = state.clone();
    let cid = chat_id.to_owned();
    let hover = palette.row_hover;
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(9.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            Icon::new(AssetIcon::ListChecks)
                .size(px(13.5))
                .text_color(palette.accent),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .child(format!("Plan in Overview ({done}/{total} steps)")),
        )
        .child(
            div()
                .id(SharedString::from(format!("plan-ov-{slot_tag}-{plan_id}")))
                .h(px(22.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .on_click(move |_, _, cx| {
                    ov_st.update(cx, |s, cx| {
                        s.overlay = Some(ActiveOverlay::Overview);
                        cx.notify();
                    });
                })
                .child("View tasks"),
        )
        .child(
            div()
                .id(SharedString::from(format!("plan-go-{slot_tag}-{plan_id}")))
                .h(px(22.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(palette.accent)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_inverse)
                .on_click(move |_, _, cx| {
                    let target = cid.clone();
                    go_st.update(cx, |s, cx| {
                        let _ = s.dispatch_prompt_to_chat(
                            Some(target),
                            "Proceed with this plan.".to_owned(),
                            false,
                            cx,
                        );
                    });
                })
                .child("Proceed"),
        )
        .into_any_element()
}

pub(super) fn render_working_item(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    live: bool,
    ctx: &TurnRenderCtx<'_>,
    hl: FindHighlight,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    match &item.content {
        ItemContent::ThoughtSummary { summary } => render_thought(
            pane_ref,
            item,
            summary.as_str(),
            live,
            ctx.shimmer_phase,
            palette,
            pane,
        ),
        ItemContent::ToolCall { presentation, .. } => {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_open = pane_ref.expanded_shells.contains(&sh_key);
            render_tool_item(
                &ToolItemProps {
                    slot_tag,
                    item_id: item.id.as_str(),
                    chat_id: ctx.chat_id,
                    harness_brand: ctx.harness_brand,
                    created_at: item.created_at,
                    ended_at: item.terminal_at.unwrap_or(item.updated_at),
                    presentation,
                    tool_state: item.tool_state,
                    shell_expanded: sh_open,
                    shimmer_phase: ctx.shimmer_phase,
                },
                pane,
                &pane_ref.state,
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
        ItemContent::Collaboration {
            label,
            summary,
            receiver_labels,
            agent_key,
            agent_keys,
            ..
        } => {
            let role = receiver_labels
                .as_slice()
                .first()
                .map(|r| r.as_str())
                .unwrap_or_else(|| label.as_str());
            let child_id = agent_key
                .as_ref()
                .map(|k| k.as_str())
                .or_else(|| agent_keys.as_slice().first().map(|k| k.as_str()));
            let dur =
                format_work_duration(item.created_at, item.terminal_at.unwrap_or(item.updated_at));
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-col-{slot_tag}-{}", item.id.as_str()),
                    parent_chat_id: ctx.chat_id,
                    item_id: item.id.as_str(),
                    child_thread_id: child_id,
                    role_label: role,
                    summary: summary.as_str(),
                    status_tag: dur.as_deref(),
                    brand: ctx.harness_brand,
                    model: None,
                },
                &pane_ref.state,
                palette,
            )
        }
        _ => div().into_any_element(),
    }
}

pub(super) fn render_final_md(
    pane: &ChatPane,
    props: &AssistantMdProps<'_>,
    p: &SagePalette,
) -> AnyElement {
    if props.text.contains("```") || props.text.contains("<svg") {
        let segs = split_mermaid_blocks(props.text);
        if has_mermaid_blocks(&segs) {
            let id_pre = format!("md-{}-{}", props.slot_tag, props.item_id);
            let h = (props.hl.is_match, props.hl.is_active);
            return v_flex()
                .w_full()
                .gap(px(6.0))
                .child(render_markdown_with_mermaid(
                    &id_pre,
                    segs,
                    None,
                    h,
                    pane.state.clone(),
                    p,
                ))
                .child(render_assistant_footer(props, pane.state.clone(), p))
                .into_any_element();
        }
    }
    render_assistant_markdown(props, pane.state.clone(), p)
}

pub(super) fn render_working_md(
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
