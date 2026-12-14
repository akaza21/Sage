//! Strict chronological turn rendering: right-aligned user bubbles (with inline image chips),
//! interleaved timed Thoughts, shimmering live tool rollups, viewed images, clickable Subagents,
//! and prose. Tasks/Plans live inside Overview rather than cluttering top of transcript.

use std::collections::{HashMap, HashSet};

use gpui::{Entity, IntoElement, ParentElement, Styled, hsla, px};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, ItemProjection, PlanEntryState, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::display_prefs::{
    collapsed_turn_summary_label, is_working_item_visible, render_collapsed_turn_header,
    should_collapse_completed_turn,
};
use super::error_format::{format_turn_error_for_harness, should_render_turn_terminal_banner};
use super::file_edits::{FileEditsProps, render_file_edits_card};
use super::format::{
    PlanProceedGate, build_plan_proceed_prompt, collect_turn_file_changes, format_work_duration,
    should_show_plan_proceed, turn_work_bounds,
};
use super::images_strip::{ViewedImagesProps, render_viewed_images_section};
use super::items::AssistantMdProps;
use super::rollup::{RollupRenderCtx, render_rollup};
use super::shimmer::render_shimmer_text;
use super::turn_items::{
    CompactPlanProceedProps, TurnRenderCtx, render_compact_plan_proceed, render_final_md,
    render_working_item,
};
use super::user_bubble::{UserBubbleProps, UserImageChip, render_user_bubble};
use crate::state::LightboxImageItem;
use crate::theme::SagePalette;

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

    let attached_images: Vec<UserImageChip> = vm
        .attachment_item_ids
        .iter()
        .enumerate()
        .filter_map(|(idx, aid)| {
            let &(_, item) = by_id.get(aid.as_str())?;
            let ItemContent::Image {
                media_type,
                data_url,
                ..
            } = &item.content
            else {
                return None;
            };
            let ext = media_type.as_str().rsplit('/').next().unwrap_or("png");
            let label = ctx
                .resolved_attachment_names
                .get(idx)
                .cloned()
                .flatten()
                .unwrap_or_else(|| format!("image-{}.{ext}", idx + 1));
            let decoded = ctx.resolved_attachments.get(idx).cloned().flatten();
            let lightbox = LightboxImageItem {
                label: label.clone(),
                caption: "Attached image".to_owned(),
                data_url: Some(data_url.as_str().to_owned()),
                resource: None,
                decoded: decoded.clone(),
                render_image: None,
                diagram_source: None,
            };
            Some(UserImageChip {
                label,
                decoded,
                lightbox,
            })
        })
        .collect();

    let mut col = v_flex().gap(px(12.0)).w_full();
    let mut first_prompt_text: Option<&str> = None;

    for (pidx, pid) in vm.prompt_item_ids.iter().enumerate() {
        if let Some(&(idx, item)) = by_id.get(pid.as_str())
            && let ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } = &item.content
            && !text.as_str().is_empty()
        {
            if first_prompt_text.is_none() {
                first_prompt_text = Some(text.as_str());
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
                    text: text.as_str(),
                    created_at: item.created_at,
                    expanded: pane_ref.expanded_prompts.contains(&exp_key),
                    chat_id: ctx.chat_id,
                    can_retry: !ctx.chat_running && vm.terminal,
                    hl,
                    attached_images: imgs,
                },
                pane,
                pane_ref.state.clone(),
                palette,
            ));
        }
    }

    let rollup_ctx = RollupRenderCtx {
        chat_id: ctx.chat_id,
        harness_brand: ctx.harness_brand,
        shimmer_phase: ctx.shimmer_phase,
        transcript_display: ctx.transcript_display,
        turn_items: turn.items.as_slice(),
    };
    let visible_action_count = vm
        .working_item_ids
        .iter()
        .filter(|wid| vm.final_answer_id.as_ref() != Some(*wid))
        .filter(|wid| {
            by_id
                .get(wid.as_str())
                .is_some_and(|&(_, item)| is_working_item_visible(item, ctx.transcript_display))
        })
        .count();
    let collapse_turn =
        should_collapse_completed_turn(ctx.transcript_display, !vm.running && vm.terminal)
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
                working_nodes.push(render_rollup(
                    pane_ref,
                    &key,
                    rollup,
                    &by_id,
                    &rollup_ctx,
                    palette,
                    pane,
                ));
                continue;
            }
            if let Some(&(idx, item)) = by_id.get(wid.as_str())
                && is_working_item_visible(item, ctx.transcript_display)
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
        let (turn_start, turn_end) =
            turn_work_bounds(turn.created_at, turn.terminal_at, turn.updated_at);
        let label = collapsed_turn_summary_label(turn_start, turn_end, visible_action_count);
        let mut group =
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(4.0))
                .child(render_collapsed_turn_header(
                    turn_key,
                    label,
                    turn_expanded,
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
        }
        col = col.child(group);
    } else {
        for node in working_nodes {
            col = col.child(node);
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

    if let Some(aid) = &vm.final_answer_id
        && let Some(&(idx, item)) = by_id.get(aid.as_str())
        && let ItemContent::Text { text, .. } = &item.content
    {
        let hl = pane_ref.highlight_for(idx, ctx.active_find, ctx.find_query);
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

    if let Some(plan_id) = &vm.plan_item_id
        && let Some(&(_, item)) = by_id.get(plan_id.as_str())
        && let ItemContent::Plan { entries, .. } = &item.content
    {
        let total = entries.as_slice().len();
        let done = entries
            .as_slice()
            .iter()
            .filter(|e| e.state == PlanEntryState::Completed)
            .count();
        if total > 0
            && let Some(cid) = ctx.chat_id
        {
            let show_proceed = should_show_plan_proceed(PlanProceedGate {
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
                build_plan_proceed_prompt(entries.as_slice())
            } else {
                String::new()
            };
            col = col.child(render_compact_plan_proceed(
                &CompactPlanProceedProps {
                    slot_tag,
                    plan_id: plan_id.as_str(),
                    chat_id: cid,
                    done,
                    total,
                    show_proceed,
                    proceed_prompt,
                },
                &pane_ref.state,
                palette,
            ));
        }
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
        let formatted = format_turn_error_for_harness(
            turn.terminal_reason.as_ref(),
            item_error,
            vm.stopped || turn.state == TurnState::Cancelled,
            sage_core::time::now_millis(),
            ctx.harness_display_name,
        );
        let err_key = format!("{slot_tag}-err-{}", turn.id.as_str());
        let details_expanded = pane_ref.expanded_turns.contains(&err_key);
        col = col.child(render_turn_error_banner(
            &TurnErrorBannerProps {
                slot_tag,
                turn_id: turn.id.as_str(),
                formatted: &formatted,
                details_expanded,
                retry_prompt: first_prompt_text,
                chat_id: ctx.chat_id,
                can_retry: ctx.is_latest_turn
                    && !ctx.chat_running
                    && (vm.terminal
                        || turn.state == TurnState::Cancelled
                        || turn.terminal_reason.is_some()),
            },
            pane,
            &pane_ref.state,
            palette,
        ));
    } else if vm.running && vm.final_answer_id.is_none() {
        let working_text = format_work_duration(turn.created_at, sage_core::time::now_millis())
            .map_or_else(|| "Working…".to_owned(), |dur| format!("Working for {dur}"));
        let glow = if palette.is_dark {
            hsla(0.0, 0.0, 0.98, 1.0)
        } else {
            palette.accent
        };
        let pulse = 0.4 + 0.6 * ((ctx.shimmer_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5);
        col = col.child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .text_size(px(13.0))
                .text_color(palette.text_muted)
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(13.0))
                        .text_color(palette.accent.opacity(pulse)),
                )
                .child(render_shimmer_text(
                    &working_text,
                    true,
                    ctx.shimmer_phase,
                    palette.text_muted,
                    glow,
                )),
        );
    }
    col
}
