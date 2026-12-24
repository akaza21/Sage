//! 0ms optimistic sent user bubble + live shimmering `Thinking…` indicator rendered
//! immediately on Enter/Send while SQLite/ACP session activation completes.

use std::time::Duration;

use gpui::{
    AnyElement, App, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Styled, div, hsla, px,
};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};
use sage_domain::harness::HarnessDefinition;

use super::ChatPane;
use super::items::FindHighlight;
use super::shimmer::render_shimmer_text;
use super::turn::render_reply_author;
use super::user_bubble::{UserBubbleProps, UserImageChip, render_user_bubble};
use crate::agent::widgets::conversation_column;
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use crate::state::{DRAFT_CHAT_KEY, LightboxImageItem, PendingSendTurn, WorkbenchState};
use crate::theme::SagePalette;

pub(super) async fn next_shimmer_frame(cx: &AsyncApp) {
    let ms = cx.update(|cx| if cx.reduce_motion() { 1_000 } else { 60 });
    let frame = Duration::from_millis(ms);
    cx.background_executor().timer(frame).await;
}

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
                    next_shimmer_frame(cx).await;
                    let keep = this
                        .update(cx, |pane, cx| {
                            let s = pane.state.read(cx);
                            let on_screen = pane.slot.is_on_screen(s);
                            let cid = resolve_slot_chat_id(s, pane.slot);
                            let key = cid.as_deref().unwrap_or(DRAFT_CHAT_KEY);
                            let still_pending = on_screen && s.pending_send_turns.contains_key(key);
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
    harness: Option<&HarnessDefinition>,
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
                text_overlay: None,
                hit_index: None,
            },
        })
        .collect();
    let exp_key = format!("{slot_tag}-p-pending-{}", pending.client_intent_id);
    let bubble = render_user_bubble(
        &UserBubbleProps {
            slot_tag,
            item_id: &format!("pending-{}", pending.client_intent_id),
            turn_id: "",
            session_id: "",
            text: &pending.display_text,
            created_at: pending.created_at_ms,
            expanded: pane_ref.expanded_prompts.contains(&exp_key),
            chat_id,
            can_retry: false,
            actions: Default::default(),
            rewind_menu_open: false,
            has_unloaded_newer: false,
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

    let author = harness.map(|h| render_reply_author(h, palette));
    v_flex()
        .gap(px(12.0))
        .w_full()
        .child(bubble)
        .children(author)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .text_size(px(13.0))
                .text_color(palette.text_muted)
                .child(crate::loading::render_spinner(
                    gpui::SharedString::from(format!("pending-turn-spin-{}", pane_ref.slot.tag())),
                    crate::loading::SpinnerSize::Sm,
                    palette.accent,
                    true,
                ))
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
    let mut strip = conversation_column()
        .flex()
        .flex_col()
        .debug_selector(|| "session-notices-strip".into())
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

pub(super) fn chat_has_live_work(chat: &crate::state::LoadedChat) -> bool {
    chat.view.cancellable_turn_id.is_some()
        || chat.view.turns.iter().any(|t| {
            t.running || t.live_thought_id.is_some() || t.tool_rollups.iter().any(|r| r.live)
        })
}

pub(super) fn pane_activity_flags(
    s: &WorkbenchState,
    slot: ChatSlot,
    chat_id: Option<&str>,
) -> (bool, bool, bool) {
    let on_screen = slot.is_on_screen(s);
    let chat_key = chat_id.unwrap_or(crate::state::DRAFT_CHAT_KEY);
    let loaded = chat_id.and_then(|id| s.chat_pages.get(id));
    let pending = s.pending_send_turns.contains_key(chat_key);
    (
        on_screen && loaded.is_some_and(chat_has_live_work),
        on_screen && pending,
        loaded.is_some_and(|l| {
            !l.view.turns.is_empty() || !s.queued_prompts_for(chat_key).is_empty()
        }),
    )
}
