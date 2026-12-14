//! Individual working item renderer, compact Plan-in-Overview bar, and Mermaid-aware Markdown
//! dispatch extracted from `turn.rs`.

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, FontWeight, Image, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::approval_ui::render_resolved_permission_pill;
use super::cards::{ToolItemProps, render_tool_item};
use super::display_prefs::resolve_disclosure;
use super::error_format::format_turn_error;
use super::format::format_work_duration;
use super::header::FindMatch;
use super::images_strip::CollectedImage;
use super::items::{
    AssistantMdProps, FindHighlight, match_pill, render_assistant_footer,
    render_assistant_markdown, render_info_pill, render_working_markdown,
};
use super::rollup::{ThoughtRenderProps, render_thought};
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::subagent_view::{SubagentRowProps, render_subagent_row};
use super::tool_detail::default_tool_expanded;
use super::tool_extra::{render_compaction_notice, render_unsupported_pill};
use super::user_bubble::{UserBubbleProps, render_user_bubble};
use crate::mermaid::{
    SegmentedFindCtx, has_mermaid_blocks, render_markdown_with_mermaid, split_mermaid_blocks,
};
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct TurnRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub base_item_idx: usize,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
    pub transcript_display: TranscriptDisplayPrefs,
    pub viewed_images: &'a [CollectedImage],
    pub resolved_images: &'a [Option<Arc<Image>>],
    pub resolved_attachments: &'a [Option<Arc<Image>>],
    pub resolved_attachment_names: &'a [Option<String>],
    pub turn_items: &'a [ItemProjection],
}

pub(super) struct CompactPlanProceedProps<'a> {
    pub slot_tag: &'a str,
    pub plan_id: &'a str,
    pub chat_id: &'a str,
    pub done: usize,
    pub total: usize,
    pub show_proceed: bool,
    pub proceed_prompt: String,
}

pub(super) fn render_compact_plan_proceed(
    props: &CompactPlanProceedProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let CompactPlanProceedProps {
        slot_tag,
        plan_id,
        chat_id,
        done,
        total,
        show_proceed,
        ref proceed_prompt,
    } = *props;
    let ov_st = state.clone();
    let go_st = state.clone();
    let cid = chat_id.to_owned();
    let prompt_to_send = proceed_prompt.clone();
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
        .when(show_proceed, |row| {
            row.child(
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
                        let prompt = prompt_to_send.clone();
                        go_st.update(cx, |s, cx| {
                            let _ = s.dispatch_prompt_to_chat(Some(target), prompt, false, cx);
                        });
                    })
                    .child("Proceed"),
            )
        })
        .into_any_element()
}

pub(super) fn render_working_item(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    live: bool,
    ctx: &TurnRenderCtx<'_>,
    hl: FindHighlight<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    match &item.content {
        ItemContent::ThoughtSummary { summary } => {
            if ctx.transcript_display.hide_thinking_blocks {
                return div().into_any_element();
            }
            render_thought(
                pane_ref,
                &ThoughtRenderProps {
                    item,
                    summary: summary.as_str(),
                    live,
                    shimmer_phase: ctx.shimmer_phase,
                    prefs: ctx.transcript_display,
                },
                palette,
                pane,
            )
        }
        ItemContent::ToolCall {
            presentation,
            input_summary,
            output_summary,
        } => {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_default =
                default_tool_expanded(presentation, item.tool_state, ctx.transcript_display);
            let sh_open = resolve_disclosure(&pane_ref.shell_overrides, &sh_key, sh_default);
            render_tool_item(
                &ToolItemProps {
                    slot_tag,
                    item,
                    chat_id: ctx.chat_id,
                    harness_brand: ctx.harness_brand,
                    presentation,
                    input_summary: input_summary.as_ref().map(|s| s.as_str()),
                    output_summary: output_summary.as_ref().map(|s| s.as_str()),
                    turn_items: ctx.turn_items,
                    shell_expanded: sh_open,
                    shell_default_expanded: sh_default,
                    shimmer_phase: ctx.shimmer_phase,
                },
                pane,
                &pane_ref.state,
                palette,
            )
        }
        ItemContent::UserPrompt { text } => {
            if text.as_str().trim().is_empty() {
                return div().into_any_element();
            }
            let exp_key = format!("{slot_tag}-p-{}", item.id.as_str());
            render_user_bubble(
                &UserBubbleProps {
                    slot_tag,
                    item_id: item.id.as_str(),
                    text: text.as_str(),
                    created_at: item.created_at,
                    expanded: pane_ref.expanded_prompts.contains(&exp_key),
                    chat_id: ctx.chat_id,
                    can_retry: false,
                    hl,
                    attached_images: &[],
                },
                pane,
                pane_ref.state.clone(),
                palette,
            )
            .into_any_element()
        }
        ItemContent::CompactionNotice {} => render_compaction_notice(palette),
        ItemContent::Unsupported {
            category, summary, ..
        } => render_unsupported_pill(category.as_str(), summary.as_str(), palette),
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
            let formatted = format_turn_error(
                None,
                Some(message.as_str()),
                false,
                sage_core::time::now_millis(),
            );
            let err_key = format!("{slot_tag}-err-{}", item.id.as_str());
            let details_expanded = pane_ref.expanded_turns.contains(&err_key);
            render_turn_error_banner(
                &TurnErrorBannerProps {
                    slot_tag,
                    turn_id: item.id.as_str(),
                    formatted: &formatted,
                    details_expanded,
                    retry_prompt: None,
                    chat_id: ctx.chat_id,
                    can_retry: false,
                },
                pane,
                &pane_ref.state,
                palette,
            )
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
            let status_tag = if item.terminal_at.is_none() {
                Some("running")
            } else {
                dur.as_deref()
            };
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-col-{slot_tag}-{}", item.id.as_str()),
                    parent_chat_id: ctx.chat_id,
                    item_id: item.id.as_str(),
                    child_thread_id: child_id,
                    role_label: role,
                    summary: summary.as_str(),
                    status_tag,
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
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(props.slot_tag));
            return v_flex()
                .w_full()
                .gap(px(6.0))
                .child(render_markdown_with_mermaid(
                    &id_pre,
                    segs,
                    None,
                    Some(SegmentedFindCtx {
                        item_id: props.item_id,
                        is_match: props.hl.is_match,
                        is_active: props.hl.is_active,
                        query: props.hl.query,
                        active_seg: props.hl.active_seg,
                        active_occurrence: props.hl.active_occurrence,
                        scroll_handle: pane.scroll_handle.clone(),
                    }),
                    scope,
                    pane.state.clone(),
                    p,
                ))
                .child(render_assistant_footer(props, pane.state.clone(), p))
                .into_any_element();
        }
    }
    render_assistant_markdown(props, pane.scroll_handle.clone(), pane.state.clone(), p)
}

pub(super) fn render_working_md(
    pane: &ChatPane,
    id: &str,
    text: &str,
    hl: FindHighlight<'_>,
    p: &SagePalette,
) -> AnyElement {
    let tag = pane.slot.tag();
    if text.contains("```") || text.contains("<svg") {
        let segs = split_mermaid_blocks(text);
        if has_mermaid_blocks(&segs) {
            let id_pre = format!("wmd-{tag}-{id}");
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(tag));
            let md = render_markdown_with_mermaid(
                &id_pre,
                segs,
                None,
                Some(SegmentedFindCtx {
                    item_id: id,
                    is_match: hl.is_match,
                    is_active: hl.is_active,
                    query: hl.query,
                    active_seg: hl.active_seg,
                    active_occurrence: hl.active_occurrence,
                    scroll_handle: pane.scroll_handle.clone(),
                }),
                scope,
                pane.state.clone(),
                p,
            );
            if hl.is_match {
                return v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(h_flex().child(match_pill(hl.is_active, p)))
                    .child(md)
                    .into_any_element();
            }
            return md;
        }
    }
    render_working_markdown(tag, id, text.to_owned(), hl, pane.scroll_handle.clone(), p)
}
