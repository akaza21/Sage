use std::rc::Rc;

use gpui::{App, Context, Entity, KeyDownEvent, Pixels, Point, ScrollEvent, Window, px};

use super::ChatPane;
use super::folded_attempts::row_of_turn;
use super::message_marks::SPACE_ABOVE_MESSAGE;
use super::selection_scope::SelectionScope;
use crate::markdown::JumpAnchorSlot;
pub(super) use sage_gpui_core::scroll_owner::{
    RevealIntercept, ScrollWriteKind, TranscriptScrollOwner, offset_after, offset_at_bottom,
};
use sage_gpui_core::state::ChatScrollMemory;

impl ChatPane {
    pub(super) fn scope(&self) -> SelectionScope {
        SelectionScope::chat(self.slot.tag())
    }

    fn write_offset(&self, y: Pixels, cx: &mut App) {
        let kind = ScrollWriteKind::ExplicitJump;
        TranscriptScrollOwner::apply_offset(self.scope(), &self.scroll_handle, kind, y, cx);
    }

    pub(super) fn stop_following(&mut self) {
        self.follow_bottom.pause();
        self.resize_anchor.clear_anchor();
    }

    pub(super) fn jump_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.drop_jump(cx);
        self.earlier_turns.clear();
        self.follow_bottom.reset();
        TranscriptScrollOwner::apply_scroll_to_bottom(
            self.scope(),
            &self.scroll_handle,
            ScrollWriteKind::ExplicitJump,
            cx,
        );
    }

    pub(super) fn jump_to_latest_turns(&mut self, cx: &mut Context<Self>) {
        self.jump_to_bottom(cx);
        cx.notify();
    }

    pub(super) fn jump_to_row(&mut self, row: usize, cx: &mut App) {
        TranscriptScrollOwner::allows(self.scope(), ScrollWriteKind::ExplicitJump, cx);
        self.scroll_handle.scroll_to_item(row);
    }

    pub(super) fn on_user_scroll(
        &mut self,
        ev: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        TranscriptScrollOwner::note_user_scroll(self.scope(), ev, cx);
        self.cancel_width_restore(cx);
        self.trim_room_below(cx);
        if let Some(chat_id) = self.last_chat_id.as_deref() {
            self.remember_scroll(chat_id, cx);
        }
        self.capture_anchor_next_frame(window, cx);
        self.maybe_load_on_scroll(cx);
        if self.selection.composer.is_some() {
            cx.notify();
        }
    }

    fn remember_scroll(&self, chat_id: &str, cx: &mut App) {
        let y = f32::from(self.scroll_handle.offset().y);
        ChatScrollMemory::record(chat_id, y, self.follow_bottom.is_following(), cx);
    }

    /// Whether the place kept for this chat was restored in this frame.
    pub(super) fn sync_chat_scroll_memory(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat_id) = chat_id else {
            return false;
        };
        let Some(saved) = ChatScrollMemory::take_pending_restore(chat_id, cx) else {
            self.remember_scroll(chat_id, cx);
            return false;
        };
        if saved.following {
            self.follow_bottom.reset();
            return true;
        }
        self.show_saved_place(saved.scroll_y, cx);
        let chat_id = chat_id.to_owned();
        cx.on_next_frame(window, move |pane, _, cx| {
            pane.show_saved_place(saved.scroll_y, cx);
            ChatScrollMemory::record(&chat_id, saved.scroll_y, false, cx);
        });
        true
    }

    fn show_saved_place(&mut self, y: f32, cx: &mut App) {
        self.follow_bottom.pause();
        self.follow_bottom.sync_offset(-y);
        self.write_offset(px(y), cx);
    }

    /// Whether the message someone asked for was scrolled into view in this frame. The request
    /// waits until the pages around its message are loaded.
    pub(super) fn show_requested_message(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        let jump = state.pending_scroll_to_turn.as_ref();
        let Some(jump) = jump.filter(|jump| Some(jump.chat_id.as_str()) == chat_id) else {
            return false;
        };
        let (turn_id, item) = (jump.turn_id.clone(), jump.item_anchor_id.clone());
        let row = state.chat_pages.get(&jump.chat_id).map(|chat| {
            let turns = self.earlier_turns.chronological_turns(chat);
            let ix = (turns.iter()).position(|(_, turn, _)| turn.id.as_str() == turn_id)?;
            let first_row = usize::from(self.earlier_turns.has_load_button(&chat.page));
            Some(first_row + row_of_turn(&turns, ix, state.transcript_display))
        });
        if row == Some(None) {
            self.load_pages_to_turn(chat_id.unwrap_or_default(), turn_id, cx);
            return false;
        }
        (self.state).update(cx, |state, _| state.pending_scroll_to_turn = None);
        let Some(row) = row.flatten() else {
            return false;
        };
        if self.earlier_turns.jump_load.take().is_some() {
            self.earlier_turns.older.is_running = false;
        }
        self.stop_following();
        self.jump_to_row(row, cx);
        self.scroll_handle.scroll_to_top_of_item(row);
        if let Some(item) = item {
            let slot = JumpAnchorSlot::default();
            self.turn_window.jump_anchor = Some((item, slot.clone()));
            Self::align_with_anchor(slot, true, window, cx);
        }
        true
    }

    /// Puts the item that filled `slot` a little below the top. A later jump has its own slot,
    /// and then this one is left alone.
    fn align_with_anchor(
        slot: JumpAnchorSlot,
        waits_a_frame_more: bool,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        cx.on_next_frame(window, move |pane, window, cx| {
            let latest = pane.turn_window.jump_anchor.as_ref();
            if !latest.is_some_and(|(_, latest)| Rc::ptr_eq(latest, &slot)) {
                return;
            }
            let view = pane.scroll_handle.bounds();
            match slot.get().filter(|_| view.size.height > px(1.0)) {
                Some(item) => {
                    let too_low = item.top() - (view.top() + SPACE_ABOVE_MESSAGE);
                    pane.write_offset(offset_after(&pane.scroll_handle, too_low), cx);
                }
                None if waits_a_frame_more => {
                    return Self::align_with_anchor(slot, false, window, cx);
                }
                None => {}
            }
            pane.turn_window.jump_anchor = None;
            cx.notify();
        });
    }

    /// Whether `ev` was a key that scrolls.
    pub(super) fn scroll_on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let held = ev.keystroke.modifiers;
        if held.control
            || held.alt
            || held.platform
            || self.selection.composer.is_some()
            || self.state.read(cx).is_covered()
        {
            return false;
        }
        let handle = &self.scroll_handle;
        let page = handle.bounds().size.height.max(px(240.0)) * 0.85;
        let key = ev.keystroke.key.as_str();
        let next_y = match key {
            "pageup" => offset_after(handle, -page),
            "pagedown" => offset_after(handle, page),
            "home" => px(0.0),
            "end" => offset_at_bottom(handle),
            _ => return false,
        };
        self.scroll_by_key(next_y, cx);
        if key == "end" {
            self.follow_bottom.reset();
        }
        cx.stop_propagation();
        true
    }

    fn scroll_by_key(&mut self, next_y: Pixels, cx: &mut Context<Self>) {
        self.stop_following();
        self.write_offset(next_y, cx);
        cx.notify();
    }
}

pub(super) fn scrolls_by_key(
    pane: &Entity<ChatPane>,
) -> impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static {
    let pane = pane.clone();
    move |offset, _, cx| pane.update(cx, |pane, cx| pane.scroll_by_key(offset.y, cx))
}
