//! 0ms optimistic sent user bubble + live shimmering `Thinking…` indicator rendered
//! immediately on Enter/Send while SQLite/ACP session activation completes.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement as _, Styled, div, hsla,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};
use sage_domain::chat::WorkbenchWindowMode;

use super::ChatPane;
use super::items::FindHighlight;
use super::shimmer::render_shimmer_text;
use super::user_bubble::{UserBubbleProps, UserImageChip, render_user_bubble};
use crate::agent::resolve_slot_chat_id;
use crate::state::{DRAFT_CHAT_KEY, LightboxImageItem, PendingSendTurn, WorkbenchState};
use crate::theme::SagePalette;

/// Keeps the shimmer animation ticking smoothly at ~16fps while a `PendingSendTurn` is visible
/// in Agent mode (even before `chat_pages` has a live ACP turn), and sleeps immediately once cleared.
pub(super) fn sync_pending_shimmer_timer(
    pane: &mut ChatPane,
    has_pending: bool,
    cx: &mut Context<ChatPane>,
) {
    if has_pending {
        if pane.pending_shimmer_task.is_none() {
            pane.pending_shimmer_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    let keep = this
                        .update(cx, |pane, cx| {
                            let s = pane.state.read(cx);
                            let in_agent = s.window_mode == WorkbenchWindowMode::Agent;
                            let cid = resolve_slot_chat_id(s, pane.slot);
                            let key = cid.as_deref().unwrap_or(DRAFT_CHAT_KEY);
                            let still_pending = in_agent && s.pending_send_turns.contains_key(key);
                            if still_pending {
                                cx.notify();
                            } else {
                                pane.pending_shimmer_task = None;
                            }
                            still_pending
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    } else {
        pane.pending_shimmer_task = None;
    }
}

/// Renders the optimistic sent user bubble (including attached image chips) plus a live
/// shimmering `Thinking…` indicator directly below it.
pub(super) fn render_pending_send_turn(
    pane_ref: &ChatPane,
    pending: &PendingSendTurn,
    chat_id: Option<&str>,
    shimmer_phase: f32,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let slot_tag = pane_ref.slot.tag();
    let attached_images: Vec<UserImageChip> = pending
        .images
        .iter()
        .map(|img| UserImageChip {
            label: img.label.clone(),
            decoded: img.decoded.clone(),
            lightbox: LightboxImageItem {
                label: img.label.clone(),
                caption: "Attached image".to_owned(),
                data_url: None,
                resource: None,
                decoded: img.decoded.clone(),
                render_image: None,
                diagram_source: None,
            },
        })
        .collect();
    let exp_key = format!("{slot_tag}-p-pending-{}", pending.client_intent_id);
    let bubble = render_user_bubble(
        &UserBubbleProps {
            slot_tag,
            item_id: &format!("pending-{}", pending.client_intent_id),
            text: &pending.display_text,
            created_at: pending.created_at_ms,
            expanded: pane_ref.expanded_prompts.contains(&exp_key),
            chat_id,
            can_retry: false,
            hl: FindHighlight::default(),
            attached_images: &attached_images,
        },
        pane,
        pane_ref.state.clone(),
        palette,
    );

    let elapsed_ms = i64::try_from(pending.started_at.elapsed().as_millis()).unwrap_or(0);
    let thinking_text = if elapsed_ms >= 2_000 {
        super::format::format_work_duration(0, elapsed_ms)
            .map_or_else(|| "Thinking…".to_owned(), |d| format!("Thinking for {d}…"))
    } else {
        "Thinking…".to_owned()
    };
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let pulse = 0.4 + 0.6 * ((shimmer_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5);

    v_flex().gap(px(12.0)).w_full().child(bubble).child(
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
                &thinking_text,
                true,
                shimmer_phase,
                palette.text_muted,
                glow,
            )),
    )
}

/// Renders up to 3 non-diagnostic session notices above the Composer.
pub(super) fn render_session_notices_strip(
    notices: &[&SessionNotice],
    palette: &SagePalette,
) -> AnyElement {
    let mut strip = v_flex()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(20.0))
        .pb(px(4.0))
        .gap(px(4.0));
    for notice in notices.iter().rev().take(3) {
        let tone = match notice.level {
            SessionNoticeLevel::Error => palette.danger,
            SessionNoticeLevel::Warning => palette.warning,
            SessionNoticeLevel::Info => palette.text_muted,
        };
        strip = strip.child(
            h_flex()
                .px(px(10.0))
                .py(px(5.0))
                .gap(px(7.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .child(div().size(px(6.0)).rounded_full().bg(tone).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .text_color(palette.text_secondary)
                        .child(notice.text.as_str().to_owned()),
                ),
        );
    }
    strip.into_any_element()
}

pub(super) fn render_chat_overview_overlay(
    state: &Entity<WorkbenchState>,
    slot_tag: &str,
    viewport_h: f32,
    palette: SagePalette,
    cx: &App,
) -> AnyElement {
    let scrim_st = state.clone();
    let close_st = state.clone();
    let max_h_px = (viewport_h - 104.0).clamp(220.0, 560.0);
    let pop = crate::shell::render_overview_popover(
        state,
        palette,
        max_h_px,
        move |_, _, cx| {
            close_st.update(cx, |st, cx| st.dismiss_overview_for_active_turn(cx));
        },
        cx,
    );
    let scrim_bg = hsla(0.0, 0.0, 0.0, if palette.is_dark { 0.16 } else { 0.06 });
    div()
        .id(SharedString::from(format!("overview-scrim-{slot_tag}")))
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(scrim_bg)
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            scrim_st.update(cx, |st, cx| st.dismiss_overview_for_active_turn(cx));
        })
        .child(
            div()
                .id(SharedString::from(format!("overview-host-{slot_tag}")))
                .absolute()
                .top(px(8.0))
                .right(px(12.0))
                .max_w(relative(0.94))
                .occlude()
                .child(pop),
        )
        .into_any_element()
}

pub(super) fn handle_pane_focus_click(
    focus_st: &Entity<WorkbenchState>,
    focus_cid: Option<&str>,
    slot_tag: &str,
    focus_comp: &Entity<super::super::composer::ComposerView>,
    window: &mut gpui::Window,
    cx: &mut App,
) {
    if let Some(cid) = focus_cid {
        focus_st.update(cx, |st, cx| st.focus_visible_chat(cid.to_owned(), cx));
    }
    let (stuck_in_other_composer, on_root_fallback) = {
        let s = focus_st.read(cx);
        let other = s
            .focused_composer_handle
            .as_ref()
            .is_some_and(|(tag, fh)| *tag != slot_tag && fh.is_focused(window));
        let root = s
            .root_focus_handle
            .as_ref()
            .is_some_and(|fh| fh.is_focused(window));
        (other, root)
    };
    if stuck_in_other_composer || on_root_fallback || window.focused(cx).is_none() {
        let ta_fh = focus_comp.read(cx).textarea_focus_handle(cx);
        window.focus(&ta_fh, cx);
    }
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
            gpui_component::Icon::new(gpui_kit_assets::IconName::ListChecks)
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
                        s.overlay = Some(crate::state::ActiveOverlay::Overview);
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
                    .font_weight(gpui::FontWeight::SEMIBOLD)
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

pub(super) fn chat_has_live_work(chat: &crate::state::LoadedChat) -> bool {
    chat.view.cancellable_turn_id.is_some()
        || chat.view.turns.iter().any(|t| {
            t.running || t.live_thought_id.is_some() || t.tool_rollups.iter().any(|r| r.live)
        })
}

pub(super) fn pane_activity_flags(s: &WorkbenchState, chat_id: Option<&str>) -> (bool, bool, bool) {
    let in_agent = s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent;
    let chat_key = chat_id.unwrap_or(crate::state::DRAFT_CHAT_KEY);
    let loaded = chat_id.and_then(|id| s.chat_pages.get(id));
    let pending = s.pending_send_turns.contains_key(chat_key);
    (
        in_agent && loaded.is_some_and(chat_has_live_work),
        in_agent && pending,
        loaded.is_some_and(|l| !l.view.turns.is_empty()),
    )
}

/// Consumes any queued `"Jump to message"` scroll request for `chat_id` (`AR1`), scrolling the
/// transcript directly to that turn via `TranscriptScrollOwner::apply_scroll_to_item`.
pub(super) fn consume_pending_scroll_to_turn(
    pane_ref: &mut ChatPane,
    chat_id: Option<&str>,
    scope: super::selectable_md::SelectionScope,
    cx: &mut Context<ChatPane>,
) -> bool {
    let cid = match chat_id {
        Some(c) => c,
        None => return false,
    };
    let target_idx = {
        let s = pane_ref.state.read(cx);
        let Some((_, target_tid)) = s.pending_scroll_to_turn.as_ref().filter(|(c, _)| c == cid)
        else {
            return false;
        };
        s.chat_pages.get(cid).and_then(|chat| {
            let offset = usize::from(pane_ref.earlier_turns.has_load_button(&chat.page));
            pane_ref
                .earlier_turns
                .chronological_turns(chat)
                .iter()
                .position(|(_, p, _)| p.id.as_str() == target_tid)
                .map(|idx| idx + offset)
        })
    };
    pane_ref
        .state
        .update(cx, |s, _| s.pending_scroll_to_turn = None);
    let Some(item_idx) = target_idx else {
        return false;
    };
    pane_ref.follow_bottom.pause();
    pane_ref.resize_anchor.clear_anchor();
    super::scroll_owner::TranscriptScrollOwner::apply_scroll_to_item(
        scope,
        &pane_ref.scroll_handle,
        item_idx,
        cx,
    );
    true
}
