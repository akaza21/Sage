//! Individual working item renderer, compact Plan-in-Overview bar, and Mermaid-aware Markdown
//! dispatch extracted from `turn.rs`.

use std::sync::Arc;

use gpui::{AnyElement, Entity, Image, IntoElement, ParentElement, Styled, div, px};
use gpui_component::v_flex;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_ui_model::SubagentUiState;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::annotations::ScopedAnnotationMarks;
use super::approval_ui::render_resolved_permission_pill;
use super::artifact_card::ArtifactCardRenderCtx;
use super::cards::{ToolItemProps, render_tool_item};
use super::display_prefs::{default_tool_expanded, resolve_disclosure};
use super::error_format::format_turn_error_for_harness;
use super::format::{format_work_duration, turn_work_bounds};
use super::header::FindMatch;
use super::image_cache::CollectedImage;
use super::images_strip::images_sent_with;
use super::items::{
    AssistantMdProps, FindHighlight, WorkingMdProps, render_assistant_footer,
    render_assistant_markdown, render_info_pill, render_working_markdown,
};
use super::rollup::{ThoughtRenderProps, render_thought};
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::subagent_row::{SubagentRowProps, render_subagent_row};
use super::tool_extra::{render_compaction_notice, render_unsupported_pill};
use super::user_bubble::{UserBubbleProps, render_user_bubble};
use crate::mermaid::{
    SegmentedFindCtx, has_mermaid_blocks, may_contain_diagram, render_markdown_with_mermaid,
    split_mermaid_blocks,
};
use crate::theme::SagePalette;

pub(super) struct TurnRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_display_name: Option<&'a str>,
    pub author: Option<&'a HarnessDefinition>,
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub read_only: bool,
    pub access_is_read_only: bool,
    pub auth_recovered: bool,
    pub hide_user_bubble: bool,
    pub base_item_idx: usize,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
    pub transcript_display: TranscriptDisplayPrefs,
    pub turn_actions: super::turn_actions::TurnMessageActions,
    pub viewed_images: &'a [CollectedImage],
    pub resolved_images: &'a [Option<Arc<Image>>],
    pub resolved_attachments: &'a [Option<Arc<Image>>],
    pub resolved_attachment_names: &'a [Option<String>],
    pub turn_items: &'a [ItemProjection],
    pub artifact_ctx: ArtifactCardRenderCtx<'a>,
    pub annotation_marks: Option<&'a ScopedAnnotationMarks>,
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
        ItemContent::ThoughtSummary { summary, .. } => {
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
                    harness_id: ctx.harness_id,
                    presentation,
                    input_summary: input_summary.as_ref().map(|s| s.as_str()),
                    output_summary: output_summary.as_ref().map(|s| s.as_str()),
                    turn_items: ctx.turn_items,
                    subagent_ctx: &pane_ref.subagent_ctx,
                    artifact_ctx: &ctx.artifact_ctx,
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
                    turn_id: item.turn_id.as_str(),
                    session_id: item.session_id.as_str(),
                    text: text.as_str(),
                    created_at: item.created_at,
                    expanded: pane_ref.expanded_prompts.contains(&exp_key),
                    chat_id: ctx.chat_id,
                    can_retry: false,
                    actions: super::turn_actions::TurnMessageActions::default(),
                    rewind_menu_open: false,
                    has_unloaded_newer: false,
                    hl,
                    jump_anchor: pane_ref.jump_anchor_of(item.id.as_str()),
                    attached_images: &images_sent_with(
                        item,
                        ctx.turn_items,
                        ctx.resolved_attachments,
                        ctx.resolved_attachment_names,
                    ),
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
        ItemContent::Text { text, .. } => render_working_md(
            pane_ref,
            item.id.as_str(),
            text.as_str(),
            hl,
            ctx.annotation_marks,
            palette,
        ),
        ItemContent::Error { message, .. } => {
            let formatted = format_turn_error_for_harness(
                None,
                Some(message.as_str()),
                false,
                sage_core::time::now_millis(),
                ctx.harness_display_name,
            );
            let err_key = format!("{slot_tag}-err-{}", item.id.as_str());
            let details_expanded = pane_ref.expanded_turns.contains(&err_key);
            render_turn_error_banner(
                &TurnErrorBannerProps {
                    slot_tag,
                    turn_id: item.id.as_str(),
                    session_id: "",
                    formatted: &formatted,
                    details_expanded,
                    retry_prompt: None,
                    chat_id: ctx.chat_id,
                    can_retry: false,
                    auth_recovered: ctx.auth_recovered,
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
            agent_states,
            model,
            reasoning_effort,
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
            let (start, end) = turn_work_bounds(item.created_at, item.terminal_at, item.updated_at);
            let dur = format_work_duration(start, end);
            let raw_state = child_id
                .and_then(|cid| {
                    agent_states
                        .as_slice()
                        .iter()
                        .find(|(k, _)| k.as_str() == cid)
                        .map(|(_, st)| st.as_str())
                })
                .or_else(|| agent_states.as_slice().first().map(|(_, st)| st.as_str()));
            let ui_state =
                SubagentUiState::from_native(raw_state, item.tool_state, Some(item.lifecycle));
            let identity = pane_ref.subagent_ctx.resolve_native(
                item.session_id.as_str(),
                ctx.harness_id,
                model.as_ref().map(|m| m.as_str()),
                reasoning_effort.as_ref().map(|e| e.as_str()),
            );
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-col-{slot_tag}-{}", item.id.as_str()),
                    // U2: nested Collaboration rows inside read-only subagent transcripts carry
                    // synthetic child IDs not indexed in parent session storage, so keep them
                    // non-clickable instead of opening a broken "unavailable" crumb.
                    parent_chat_id: (!ctx.read_only).then_some(ctx.chat_id).flatten(),
                    item_id: item.id.as_str(),
                    child_thread_id: child_id,
                    role_label: role.into(),
                    summary: summary.as_str(),
                    identity,
                    ui_state,
                    state_reason: None,
                    stalled: false,
                    duration_tag: dur,
                    is_followup: false,
                    workspace_mode: None,
                    access_mode: None,
                    has_stop_column: false,
                },
                &pane_ref.subagent_ctx,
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
    if may_contain_diagram(props.text) {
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
                        jump_nonce: props.hl.jump_nonce,
                        scroll_handle: pane.scroll_handle.clone(),
                        jump_anchor: pane
                            .earlier_turns
                            .jump_anchor
                            .as_ref()
                            .map(|(id, c)| (id.as_str(), c.clone())),
                        annotation_marks: props.annotation_marks,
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
    annotation_marks: Option<&ScopedAnnotationMarks>,
    p: &SagePalette,
) -> AnyElement {
    let tag = pane.slot.tag();
    if may_contain_diagram(text) {
        let segs = split_mermaid_blocks(text);
        if has_mermaid_blocks(&segs) {
            let id_pre = format!("wmd-{tag}-{id}");
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(tag));
            return render_markdown_with_mermaid(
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
                    jump_nonce: hl.jump_nonce,
                    scroll_handle: pane.scroll_handle.clone(),
                    jump_anchor: pane
                        .earlier_turns
                        .jump_anchor
                        .as_ref()
                        .map(|(aid, c)| (aid.as_str(), c.clone())),
                    annotation_marks,
                }),
                scope,
                pane.state.clone(),
                p,
            );
        }
    }
    render_working_markdown(
        &WorkingMdProps {
            slot_tag: tag,
            item_id: id,
            text,
            hl,
            annotation_marks,
        },
        pane.scroll_handle.clone(),
        pane.state.clone(),
        p,
    )
}
