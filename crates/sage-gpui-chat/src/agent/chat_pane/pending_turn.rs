//! 0ms optimistic sent user bubble + live shimmering `Thinking…` indicator rendered
//! immediately on Enter/Send while SQLite/ACP session activation completes.

use gpui::{App, Entity, IntoElement, ParentElement, Styled, px};
use gpui_component::v_flex;
use sage_domain::harness::HarnessDefinition;

use super::ChatPane;
use super::image_cache::picture;
use super::md_view::FindHighlight;
use super::shimmer::{ShimmerClock, WorkingIndicatorSpec, render_live_working_indicator};
use super::turn::render_reply_author;
use super::user_bubble::UserBubble;
use crate::agent::ChatSlot;
use sage_gpui_core::state::{PendingSendTurn, WorkbenchState};
use sage_gpui_core::theme::SagePalette;

/// Renders the optimistic sent user bubble (including attached image chips) plus a live
/// shimmering `Thinking…` indicator directly below it.
pub(super) fn render_pending_send_turn(
    pane_ref: &ChatPane,
    pending: &PendingSendTurn,
    harness: Option<&HarnessDefinition>,
    shimmer_clock: Option<&Entity<ShimmerClock>>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let images = pending.images.iter();
    let images = images.map(|image| {
        let caption = "Attached image".to_owned();
        picture(image.label.clone(), caption, image.decoded.clone())
    });
    let bubble = UserBubble {
        pane_ref,
        pane,
        palette,
        item_id: &format!("pending-{}", pending.client_intent_id),
        text: &pending.display_text,
        sent_at: pending.created_at_ms,
        images: images.collect(),
        hl: FindHighlight::default(),
        buttons: Vec::new(),
    };
    let bubble = bubble.render();
    let author = harness.map(|h| render_reply_author(h, palette));
    let key = format!(
        "shimmer-pending-{}-{}",
        pane_ref.slot.tag(),
        pending.client_intent_id
    );
    v_flex()
        .gap(px(12.0))
        .w_full()
        .child(bubble)
        .children(author)
        .child(render_live_working_indicator(
            key,
            WorkingIndicatorSpec {
                started_at_ms: pending.created_at_ms,
                prefix: "Thinking for ",
                suffix: "…",
                fallback: "Thinking…",
                min_elapsed_ms: 2_000,
            },
            shimmer_clock,
            palette,
        ))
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

pub(super) fn chat_has_live_work(chat: &sage_gpui_core::state::LoadedChat) -> bool {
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
    let chat_key = chat_id.unwrap_or(sage_gpui_core::state::DRAFT_CHAT_KEY);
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
