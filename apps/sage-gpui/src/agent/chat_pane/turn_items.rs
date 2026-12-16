//! Individual working item renderer, compact Plan-in-Overview bar, and Mermaid-aware Markdown
//! dispatch extracted from `turn.rs`.

use std::sync::Arc;

use gpui::{AnyElement, Entity, Image, IntoElement, ParentElement, Styled, div, px};
use gpui_component::v_flex;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::approval_ui::render_resolved_permission_pill;
use super::cards::{ToolItemProps, render_tool_item};
use super::display_prefs::{default_tool_expanded, resolve_disclosure};
use super::error_format::format_turn_error_for_harness;
use super::format::{format_work_duration, turn_work_bounds};
use super::header::FindMatch;
use super::image_cache::CollectedImage;
use super::items::{
    AssistantMdProps, FindHighlight, render_assistant_footer, render_assistant_markdown,
    render_info_pill, render_working_markdown,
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
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub read_only: bool,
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
            let status_tag = if item.terminal_at.is_none() {
                Some("running")
            } else {
                dur.as_deref()
            };
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-col-{slot_tag}-{}", item.id.as_str()),
                    // U2: nested Collaboration rows inside read-only subagent transcripts carry
                    // synthetic child IDs not indexed in parent session storage, so keep them
                    // non-clickable instead of opening a broken "unavailable" crumb.
                    parent_chat_id: (!ctx.read_only).then_some(ctx.chat_id).flatten(),
                    item_id: item.id.as_str(),
                    child_thread_id: child_id,
                    role_label: role,
                    summary: summary.as_str(),
                    status_tag,
                    harness_id: ctx.harness_id,
                    brand: ctx.harness_brand,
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
                            .pending_jump_anchor
                            .as_ref()
                            .map(|(id, c)| (id.as_str(), c.clone())),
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
                        .pending_jump_anchor
                        .as_ref()
                        .map(|(aid, c)| (aid.as_str(), c.clone())),
                }),
                scope,
                pane.state.clone(),
                p,
            );
        }
    }
    render_working_markdown(
        tag,
        id,
        text.to_owned(),
        hl,
        pane.scroll_handle.clone(),
        pane.state.clone(),
        p,
    )
}

pub(super) fn render_turn_plan_proceed(
    pane_ref: &ChatPane,
    vm: &sage_ui_model::TurnViewModel,
    turn: &sage_acp_store::TurnProjection,
    by_id: &std::collections::HashMap<&str, (usize, &ItemProjection)>,
    ctx: &TurnRenderCtx<'_>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let plan_id = vm.plan_item_id.as_ref()?;
    let &(_, item) = by_id.get(plan_id.as_str())?;
    let ItemContent::Plan { entries, .. } = &item.content else {
        return None;
    };
    let total = entries.as_slice().len();
    let cid = ctx.chat_id?;
    if total == 0 {
        return None;
    }
    let done = entries
        .as_slice()
        .iter()
        .filter(|e| e.state == sage_acp_store::PlanEntryState::Completed)
        .count();
    let show_proceed = !ctx.read_only
        && super::format::should_show_plan_proceed(super::format::PlanProceedGate {
            is_latest_turn: ctx.is_latest_turn,
            chat_running: ctx.chat_running,
            vm_failed: vm.failed,
            vm_stopped: vm.stopped,
            has_failure_item: vm.failure_item_id.is_some(),
            turn_state: turn.state,
            has_terminal_reason: turn.terminal_reason.is_some(),
            done,
            total,
        });
    let proceed_prompt = if show_proceed {
        super::format::build_plan_proceed_prompt(entries.as_slice())
    } else {
        String::new()
    };
    Some(
        super::pending_turn::render_compact_plan_proceed(
            &super::pending_turn::CompactPlanProceedProps {
                slot_tag: pane_ref.slot.tag(),
                plan_id: plan_id.as_str(),
                chat_id: cid,
                done,
                total,
                show_proceed,
                proceed_prompt,
            },
            &pane_ref.state,
            palette,
        )
        .into_any_element(),
    )
}
