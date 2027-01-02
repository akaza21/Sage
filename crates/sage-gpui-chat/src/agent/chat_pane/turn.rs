//! Strict chronological turn rendering: right-aligned user bubbles (with inline image chips),
//! interleaved timed Thoughts, shimmering live tool rollups, viewed images, clickable Subagents,
//! and prose. Tasks/Plans live inside Overview rather than cluttering top of transcript.

mod work;

use std::collections::HashMap;

use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Styled, div,
    px,
};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::HarnessDefinition;
use sage_ui_model::{HarnessMark, TurnViewModel};

use self::work::TurnWork;
use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::approval_ui::ended_after_denial;
use super::artifact_card::render_turn_artifact_cards;
use super::display_prefs::should_collapse_turn_work;
use super::error_format::{format_turn_error_for_turn_state, shows_terminal_banner};
use super::file_edits::render_file_edits_card;
use super::format::resolved_turn_work_bounds;
use super::images_strip::render_viewed_images;
use super::message_buttons::{button_row, copy_button, message_time};
use super::subagent_group::render_turn_subagents;
use super::turn_ctx::TurnRenderCtx;
use sage_gpui_core::state::SentPrompt;
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::words;

pub(super) fn render_reply_author(
    agent: &HarnessDefinition,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let binding = agent.binding_id.as_ref().unwrap_or(&agent.id);
    let mark = HarnessMark::from_harness(agent.brand, &agent.name, Some(binding));
    let selector = format!("reply-author-{}", agent.name);
    h_flex()
        .debug_selector(move || selector)
        .h(px(22.0))
        .gap(px(8.0))
        .child(harness_mark(&mark, 15.0, palette))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(ui_px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child(agent.name.clone()),
        )
}

pub(super) fn render_turn(
    vm: &TurnViewModel,
    ctx: &TurnRenderCtx<'_>,
    failed_attempts: Option<AnyElement>,
) -> Div {
    let (pane_ref, turn, palette) = (ctx.pane_ref, ctx.turn, ctx.palette);
    let slot_tag = pane_ref.slot.tag();
    let items = turn.items.as_slice().iter().enumerate();
    let by_id: HashMap<&str, (usize, &ItemProjection)> = items
        .map(|(at, item)| (item.id.as_str(), (ctx.base_item_idx + at, item)))
        .collect();
    let prompts = vm.prompt_item_ids.iter().enumerate();
    let prompts = prompts.filter_map(|(nth, id)| {
        let &(at, item) = by_id.get(id.as_str())?;
        let (ItemContent::UserPrompt { text } | ItemContent::Text { text, .. }) = &item.content
        else {
            return None;
        };
        let text = Some(text.as_str()).filter(|text| !text.is_empty())?;
        Some((nth, at, item, text))
    });
    let prompts: Vec<_> = prompts.collect();
    let can_retry = !ctx.read_only && !ctx.chat_running && vm.terminal;

    let shown_prompts = prompts.iter().filter(|_| !ctx.hide_user_bubble);
    let bubbles = shown_prompts.map(|&(nth, at, item, text)| {
        let hl = pane_ref.highlight_for(at, ctx.active_find, ctx.find_query);
        let retry = can_retry.then(|| {
            let id = format!("retry-u-{slot_tag}-{}", item.id.as_str());
            ctx.retry_button(id, SentPrompt::new(item.id.as_str(), text), nth == 0)
        });
        let mut buttons: Vec<_> = (retry.flatten().into_iter())
            .map(|retry| retry.into_any_element())
            .collect();
        if nth == 0 {
            buttons.extend(
                ctx.fork_button("fork-u")
                    .map(|fork| fork.into_any_element()),
            );
            buttons.extend(ctx.rewind_control());
        }
        ctx.user_bubble(item, text, hl, buttons)
    });
    let work = TurnWork {
        vm,
        ctx,
        by_id: &by_id,
    }
    .render();
    let hoists_artifacts = !ctx.read_only && should_collapse_turn_work(ctx.transcript_display);
    let artifacts = hoists_artifacts.then(|| render_turn_artifact_cards(vm, &by_id, ctx));

    let answer = (vm.final_answer_id.as_ref()).and_then(|id| by_id.get(id.as_str()));
    let answer = answer.and_then(|&(at, item)| {
        let ItemContent::Text { text, .. } = &item.content else {
            return None;
        };
        let (id, text) = (item.id.as_str(), text.as_str());
        let hl = pane_ref.highlight_for(at, ctx.active_find, ctx.find_query);
        let (marks, color) = (ctx.annotation_marks, palette.text_body);
        let answer = pane_ref.render_answer_text("md", (item, text), hl, marks, color, palette);
        let copy = copy_button(
            format!("copy-a-{slot_tag}-{id}"),
            "Copy response",
            "Copied response",
            text,
            &pane_ref.state,
        );
        let prompt = prompts.first().filter(|_| can_retry);
        let retry = prompt.and_then(|(_, _, prompt, text)| {
            let prompt = SentPrompt::new(prompt.id.as_str(), text);
            ctx.retry_button(format!("retry-a-{slot_tag}-{id}"), prompt, true)
        });
        let ended_at = item.terminal_at.unwrap_or(item.updated_at);
        let buttons = button_row("answer-actions")
            .child(copy)
            .children(retry)
            .children(ctx.fork_button("fork-a"))
            .children(message_time(
                format!("age-a-{slot_tag}-{id}"),
                ended_at,
                &pane_ref.age_clock,
                palette,
            ));
        let answer = v_flex().w_full().gap(px(6.0)).child(answer);
        Some(answer.children(vm.terminal.then_some(buttons)))
    });

    let subagents = (!ctx.read_only).then(|| render_turn_subagents(turn.id.as_str(), ctx));
    let ending = if shows_terminal_banner(vm, turn) {
        let failure = (vm.failure_item_id.as_ref()).and_then(|id| by_id.get(id.as_str()));
        let failure = failure.and_then(|(_, item)| match &item.content {
            ItemContent::Error { message, .. } => Some(message.as_str()),
            _ => None,
        });
        let first_prompt = prompts.first();
        Some(render_turn_error(
            vm,
            ctx,
            failure,
            first_prompt.map(|(_, _, item, text)| (item.id.as_str(), *text)),
        ))
    } else if vm.running && !work.shows_progress {
        let (from, _) = resolved_turn_work_bounds(turn, sage_core::time::now_millis());
        let key = format!(
            "shimmer-work-{}-{}",
            ctx.pane_ref.slot.tag(),
            turn.id.as_str()
        );
        let indicator = super::shimmer::render_live_working_indicator(
            key,
            super::shimmer::WorkingIndicatorSpec {
                started_at_ms: from,
                prefix: "Working for ",
                suffix: "",
                fallback: "Working…",
                min_elapsed_ms: 1_000,
            },
            ctx.shimmer_clock,
            palette,
        );
        Some(indicator)
    } else if ended_after_denial(turn) {
        let text = "You denied this action, and the agent stopped.";
        let line = words(12.5, palette.text_muted, text);
        Some(
            line.debug_selector(|| "ended-after-denial".into())
                .into_any_element(),
        )
    } else {
        None
    };
    v_flex()
        .gap(px(12.0))
        .w_full()
        .children(bubbles)
        .children(failed_attempts)
        .children(ctx.author.map(|agent| render_reply_author(agent, palette)))
        .children(work.before_answer)
        .children(render_viewed_images(ctx))
        .children(artifacts.into_iter().flatten())
        .children(answer)
        .children(work.after_answer)
        .children(subagents.flatten())
        .children(render_file_edits_card(ctx))
        .children(ending)
}

fn render_turn_error(
    vm: &TurnViewModel,
    ctx: &TurnRenderCtx<'_>,
    failure: Option<&str>,
    first_prompt: Option<(&str, &str)>,
) -> AnyElement {
    let (pane_ref, turn, slot_tag) = (ctx.pane_ref, ctx.turn, ctx.pane_ref.slot.tag());
    let reason = turn.terminal_reason.as_ref();
    let formatted = format_turn_error_for_turn_state(
        Some(turn.state),
        reason,
        failure,
        sage_core::time::now_millis(),
        ctx.harness_display_name,
    );
    let key = format!("{slot_tag}-err-{}", turn.id.as_str());
    let has_ended = vm.terminal || turn.state == TurnState::Cancelled || reason.is_some();
    let banner = TurnErrorBannerProps {
        slot_tag,
        turn_id: turn.id.as_str(),
        session_id: turn.session_id.as_str(),
        formatted: &formatted,
        details_expanded: pane_ref.expanded_turns.contains(&key),
        retry_prompt: first_prompt,
        chat_id: ctx.chat_id,
        can_retry: !ctx.read_only && ctx.is_latest_turn && !ctx.chat_running && has_ended,
        auth_recovered: ctx.auth_recovered,
    };
    render_turn_error_banner(&banner, ctx.pane, &pane_ref.state, ctx.palette)
}
