//! Strict chronological turn rendering: right-aligned user bubbles (with inline image chips),
//! interleaved timed Thoughts, shimmering live tool rollups, viewed images, clickable Subagents,
//! and prose. Tasks/Plans live inside Overview rather than cluttering top of transcript.

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Entity, IntoElement, ParentElement, Styled, px};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::approval::is_plan_approval_card;
use super::artifact_card::{is_hoisted_artifact_card_item, render_turn_artifact_cards};
use super::display_prefs::{
    is_working_item_visible, latest_working_item_preview, render_collapsed_turn_header,
    render_live_work_preview, resolve_disclosure, should_collapse_turn_work,
    turn_work_summary_label,
};
use super::error_format::{format_turn_error_for_turn_state, should_render_turn_terminal_banner};
use super::file_edits::{FILES_SHOWN_AT_FIRST, FileEditsProps, render_file_edits_card};
use super::format::{collect_turn_file_changes, format_work_duration, resolved_turn_work_bounds};
use super::images_strip::{
    ViewedImagesProps, collect_attached_user_images, render_viewed_images_section,
};
use super::items::AssistantMdProps;
use super::plan_card::{
    is_persistent_plan_card_item, is_redundant_plan_draft_item, render_plan_user_feedback_note,
};
use super::rollup::{RollupRenderCtx, render_rollup};
use super::shimmer::render_working_turn_indicator;
use super::turn_items::{TurnRenderCtx, render_final_md, render_working_item};
use super::user_bubble::{UserBubbleProps, UserImageChip, render_user_bubble};
use crate::theme::SagePalette;

pub(super) fn render_turn(
    pane_ref: &ChatPane,
    vm: &TurnViewModel,
    turn: &TurnProjection,
    ctx: &TurnRenderCtx<'_>,
    failed_attempts: Option<AnyElement>,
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
    let mut rollup_start: HashMap<&str, usize> = HashMap::new();
    let mut rolled_rest: HashSet<&str> = HashSet::new();
    for (ridx, rollup) in vm.tool_rollups.iter().enumerate() {
        if let Some((first, rest)) = rollup.item_ids.split_first() {
            rollup_start.insert(first.as_str(), ridx);
            for id in rest {
                rolled_rest.insert(id.as_str());
            }
        }
    }

    let attached_images = collect_attached_user_images(
        &vm.attachment_item_ids,
        &by_id,
        ctx.resolved_attachment_names,
        ctx.resolved_attachments,
    );

    let mut col = v_flex().gap(px(12.0)).w_full();
    let mut first_prompt_text: Option<&str> = None;

    for (pidx, pid) in vm.prompt_item_ids.iter().enumerate() {
        let Some(&(idx, item)) = by_id.get(pid.as_str()) else {
            continue;
        };
        let (ItemContent::UserPrompt { text } | ItemContent::Text { text, .. }) = &item.content
        else {
            continue;
        };
        if text.as_str().is_empty() {
            continue;
        }
        if first_prompt_text.is_none() {
            first_prompt_text = Some(text.as_str());
        }
        if ctx.hide_user_bubble {
            continue;
        }
        let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
        let exp_key = format!("{slot_tag}-p-{}", pid.as_str());
        let imgs: &[UserImageChip] = if pidx + 1 == vm.prompt_item_ids.len() {
            &attached_images
        } else {
            &[]
        };
        col = col.child(render_user_bubble(
            &UserBubbleProps {
                slot_tag,
                item_id: pid.as_str(),
                turn_id: turn.id.as_str(),
                session_id: turn.session_id.as_str(),
                text: text.as_str(),
                created_at: item.created_at,
                expanded: pane_ref.expanded_prompts.contains(&exp_key),
                chat_id: ctx.chat_id,
                can_retry: !ctx.read_only && !ctx.chat_running && vm.terminal,
                actions: if pidx == 0 {
                    ctx.turn_actions
                } else {
                    super::turn_actions::TurnMessageActions::default()
                },
                rewind_menu_open: pidx == 0
                    && pane_ref.rewind_menu_turn_id.as_deref() == Some(turn.id.as_str()),
                has_unloaded_newer: pane_ref.earlier_turns.has_newer_unloaded(),
                hl,
                attached_images: imgs,
            },
            pane,
            pane_ref.state.clone(),
            palette,
        ));
    }
    if let Some(attempts_el) = failed_attempts {
        col = col.child(attempts_el);
    }

    let hoist_artifacts = !ctx.read_only && should_collapse_turn_work(ctx.transcript_display);
    let rollup_ctx = RollupRenderCtx {
        chat_id: ctx.chat_id,
        harness_brand: ctx.harness_brand,
        shimmer_phase: ctx.shimmer_phase,
        transcript_display: ctx.transcript_display,
        turn_items: turn.items.as_slice(),
        artifact_ctx: &ctx.artifact_ctx,
        exclude_hoisted_artifacts: hoist_artifacts,
    };
    let has_plan_card = turn
        .items
        .as_slice()
        .iter()
        .any(is_persistent_plan_card_item);
    let has_pending_plan_approval = turn.items.as_slice().iter().any(|item| {
        matches!(
            &item.content,
            ItemContent::PermissionRequest {
                state: sage_acp_protocol::lifecycle::ServerRequestState::Received
                    | sage_acp_protocol::lifecycle::ServerRequestState::Asked,
                is_plan_approval,
                summary,
                ..
            } if is_plan_approval_card(*is_plan_approval, summary.as_str())
        )
    });
    let suppress_working = |item: &ItemProjection| -> bool {
        is_persistent_plan_card_item(item)
            || (has_plan_card && is_redundant_plan_draft_item(item))
            || (hoist_artifacts && is_hoisted_artifact_card_item(item))
    };
    let visible_working_items: Vec<&ItemProjection> = vm
        .working_item_ids
        .iter()
        .filter(|wid| vm.final_answer_id.as_ref() != Some(*wid))
        .filter_map(|wid| by_id.get(wid.as_str()).map(|&(_, item)| item))
        .filter(|item| {
            is_working_item_visible(item, ctx.transcript_display) && !suppress_working(item)
        })
        .collect();
    let visible_action_count = visible_working_items.len();
    // R7 (O5): use ONE collapse rule for running and completed turns so starting/finishing never jumps.
    let collapse_turn = !ctx.read_only
        && should_collapse_turn_work(ctx.transcript_display)
        && visible_action_count > 0;
    let turn_key = format!("{slot_tag}-turn-{}", turn.id.as_str());
    let turn_expanded = pane_ref.expanded_turns.contains(&turn_key)
        || pane_ref.find_temp_expanded_turn.as_deref() == Some(turn_key.as_str());

    let mut working_nodes = Vec::new();
    if !collapse_turn || turn_expanded {
        for wid in &vm.working_item_ids {
            if rolled_rest.contains(wid.as_str()) || vm.final_answer_id.as_ref() == Some(wid) {
                continue;
            }
            if let Some(&ridx) = rollup_start.get(wid.as_str())
                && let Some(rollup) = vm.tool_rollups.get(ridx)
            {
                let key = format!("{slot_tag}-{}-r{ridx}", turn.id.as_str());
                if let Some(el) =
                    render_rollup(pane_ref, &key, rollup, &by_id, &rollup_ctx, palette, pane)
                {
                    working_nodes.push(el);
                }
                continue;
            }
            if let Some(&(idx, item)) = by_id.get(wid.as_str())
                && is_working_item_visible(item, ctx.transcript_display)
                && !suppress_working(item)
            {
                let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
                working_nodes.push(render_working_item(
                    pane_ref,
                    item,
                    vm.running && !item.lifecycle.is_terminal(),
                    ctx,
                    hl,
                    palette,
                    pane,
                ));
            }
        }
    }
    if collapse_turn {
        let (turn_start, turn_end) = resolved_turn_work_bounds(turn, sage_core::time::now_millis());
        let label = turn_work_summary_label(vm.running, turn_start, turn_end, visible_action_count);
        let mut group =
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(4.0))
                .child(render_collapsed_turn_header(
                    turn_key,
                    label,
                    turn_expanded,
                    vm.running,
                    ctx.shimmer_phase,
                    pane,
                    palette,
                ));
        if turn_expanded && !working_nodes.is_empty() {
            let mut inner = v_flex()
                .flex_1()
                .min_w_0()
                .pl(px(13.5))
                .border_l_1()
                .border_color(palette.hairline)
                .gap(px(8.0));
            for node in working_nodes {
                inner = inner.child(node);
            }
            group = group.child(h_flex().w_full().min_w_0().pl(px(10.5)).child(inner));
        } else if vm.running
            && !turn_expanded
            && let Some(preview) =
                latest_working_item_preview(&visible_working_items, ctx.transcript_display)
        {
            group = group.child(render_live_work_preview(turn.id.as_str(), preview, palette));
        }
        col = col.child(group);
        if !turn_expanded {
            for wid in &vm.working_item_ids {
                if let Some(&(idx, item)) = by_id.get(wid.as_str())
                    && pane_ref.subagent_ctx.is_pending_spawn_approval_item(item)
                {
                    let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
                    col = col.child(render_working_item(
                        pane_ref, item, false, ctx, hl, palette, pane,
                    ));
                }
            }
        }
    } else {
        for node in working_nodes {
            col = col.child(node);
        }
    }
    // Z5: while the plan approval card is open (`Asked`), avoid duplicating the full plan above it;
    // once decided, keep the persistent Markdown plan card visible (with any Z6 user feedback note).
    if !has_pending_plan_approval {
        for wid in &vm.working_item_ids {
            if let Some(&(idx, item)) = by_id.get(wid.as_str())
                && is_persistent_plan_card_item(item)
            {
                let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
                col = col.child(render_working_item(
                    pane_ref, item, false, ctx, hl, palette, pane,
                ));
                if let Some(note_el) = render_plan_user_feedback_note(turn, palette) {
                    col = col.child(note_el);
                }
            }
        }
    }

    if !ctx.viewed_images.is_empty() {
        let img_key = format!("{slot_tag}-imgs-{}", turn.id.as_str());
        let collapsed = pane_ref.collapsed_image_strips.contains(&img_key);
        col = col.child(render_viewed_images_section(
            &ViewedImagesProps {
                slot_tag,
                turn_id: turn.id.as_str(),
                images: ctx.viewed_images,
                resolved: ctx.resolved_images,
                collapsed,
            },
            pane,
            &pane_ref.state,
            palette,
        ));
    }

    if hoist_artifacts {
        for card in render_turn_artifact_cards(
            slot_tag,
            vm,
            &by_id,
            ctx.shimmer_phase,
            &ctx.artifact_ctx,
            &pane_ref.state,
            palette,
        ) {
            col = col.child(card);
        }
    }

    if let Some(aid) = &vm.final_answer_id
        && let Some(&(idx, item)) = by_id.get(aid.as_str())
        && let ItemContent::Text { text, .. } = &item.content
    {
        let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
        let retry_prompt = (!ctx.read_only && !ctx.chat_running && vm.terminal)
            .then_some(first_prompt_text)
            .flatten();
        col = col.child(render_final_md(
            pane_ref,
            &AssistantMdProps {
                slot_tag,
                item_id: aid.as_str(),
                turn_id: turn.id.as_str(),
                session_id: turn.session_id.as_str(),
                text: text.as_str(),
                completed_at: item.terminal_at.unwrap_or(item.updated_at),
                retry_prompt,
                chat_id: ctx.chat_id,
                actions: ctx.turn_actions,
                hl,
                annotation_marks: ctx.annotation_marks,
            },
            palette,
        ));
    }

    let (file_changes, changes_truncated) = collect_turn_file_changes(turn.items.as_slice());
    if !file_changes.is_empty() {
        let diff_key = format!("{slot_tag}-diff-{}", turn.id.as_str());
        let few = file_changes.len() <= FILES_SHOWN_AT_FIRST;
        let expanded = resolve_disclosure(&pane_ref.diff_overrides, &diff_key, few);
        col = col.child(render_file_edits_card(
            &FileEditsProps {
                changes: &file_changes,
                truncated: changes_truncated,
                expanded,
                slot_tag,
                item_id: turn.id.as_str(),
                chat_id: ctx.chat_id,
                turn_id: turn.id.as_str(),
            },
            pane,
            &pane_ref.state,
            palette,
        ));
    }

    let show_terminal_banner = should_render_turn_terminal_banner(
        vm.failed,
        vm.failure_item_id.is_some(),
        vm.stopped,
        vm.terminal,
        turn.state,
        turn.terminal_reason.as_ref(),
    );
    if show_terminal_banner {
        let item_error = vm
            .failure_item_id
            .as_ref()
            .and_then(|id| by_id.get(id.as_str()))
            .and_then(|&(_, i)| match &i.content {
                ItemContent::Error { message, .. } => Some(message.as_str()),
                _ => None,
            });
        let formatted = format_turn_error_for_turn_state(
            Some(turn.state),
            turn.terminal_reason.as_ref(),
            item_error,
            sage_core::time::now_millis(),
            ctx.harness_display_name,
        );
        let err_key = format!("{slot_tag}-err-{}", turn.id.as_str());
        let retryable =
            vm.terminal || turn.state == TurnState::Cancelled || turn.terminal_reason.is_some();
        col = col.child(render_turn_error_banner(
            &TurnErrorBannerProps {
                slot_tag,
                turn_id: turn.id.as_str(),
                formatted: &formatted,
                details_expanded: pane_ref.expanded_turns.contains(&err_key),
                retry_prompt: first_prompt_text,
                chat_id: ctx.chat_id,
                can_retry: !ctx.read_only && ctx.is_latest_turn && !ctx.chat_running && retryable,
                auth_recovered: ctx.auth_recovered,
            },
            pane,
            &pane_ref.state,
            palette,
        ));
    } else if vm.running && vm.final_answer_id.is_none() && !collapse_turn {
        let (turn_start, turn_end) = resolved_turn_work_bounds(turn, sage_core::time::now_millis());
        let working_text = format_work_duration(turn_start, turn_end)
            .map_or_else(|| "Working…".to_owned(), |dur| format!("Working for {dur}"));
        col = col.child(render_working_turn_indicator(
            pane_ref.slot.tag(),
            &working_text,
            ctx.shimmer_phase,
            palette,
        ));
    }
    col
}
