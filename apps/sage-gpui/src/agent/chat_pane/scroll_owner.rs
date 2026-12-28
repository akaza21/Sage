use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, Global, KeyDownEvent, Pixels, Point, ScrollEvent, ScrollHandle,
    Window, point, px,
};

use super::ChatPane;
use super::folded_attempts::row_of_turn;
use super::message_marks::SPACE_ABOVE_MESSAGE;
use super::selection_scope::SelectionScope;
use crate::mermaid::JumpAnchorSlot;
use crate::state::ChatScrollMemory;

const USER_SCROLL_LOCK: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(super) enum ScrollWriteKind {
    ExplicitJump,
    FollowBottom,
    FindReveal,
    ResizeRestore { started_at: Instant },
    WindowingCompensate,
}

type OnReveal = dyn FnOnce(&ScrollHandle, Bounds<Pixels>, &mut Window, &mut App);

/// Runs in place of the next reveal of a line, for a restore that began at `restore`.
pub(super) struct RevealIntercept {
    pub(super) restore: Option<Instant>,
    pub(super) run: Box<OnReveal>,
}

#[derive(Default)]
struct ScopeScroll {
    user_scroll: Option<(Instant, bool)>,
    is_find_armed: bool,
    intercept: Option<RevealIntercept>,
}

impl ScopeScroll {
    fn allows(&mut self, kind: ScrollWriteKind) -> bool {
        let user = (self.user_scroll).filter(|(at, _)| at.elapsed() < USER_SCROLL_LOCK);
        match kind {
            ScrollWriteKind::ExplicitJump => {
                self.user_scroll = None;
                true
            }
            ScrollWriteKind::FollowBottom => !user.is_some_and(|(_, is_up)| is_up),
            ScrollWriteKind::FindReveal => {
                user.is_none() && std::mem::take(&mut self.is_find_armed)
            }
            ScrollWriteKind::ResizeRestore { started_at } => {
                user.is_none_or(|(at, _)| at < started_at)
            }
            ScrollWriteKind::WindowingCompensate => true,
        }
    }
}

/// Decides which writer may move a transcript. Scrolling by the user wins for a short while.
#[derive(Default)]
pub(super) struct TranscriptScrollOwner(HashMap<SelectionScope, ScopeScroll>);

impl Global for TranscriptScrollOwner {}

impl TranscriptScrollOwner {
    fn of(scope: SelectionScope, cx: &mut App) -> &mut ScopeScroll {
        cx.default_global::<Self>().0.entry(scope).or_default()
    }

    fn note_user_scroll(scope: SelectionScope, ev: &ScrollEvent, cx: &mut App) {
        let moved = ev.delta.pixel_delta(px(1.0)).y;
        if moved.abs() > px(0.01) {
            let scroll = Self::of(scope, cx);
            scroll.user_scroll = Some((Instant::now(), moved > px(0.0)));
            scroll.is_find_armed = false;
        }
    }

    pub(super) fn arm_find_reveal(scope: SelectionScope, cx: &mut App) {
        let scroll = Self::of(scope, cx);
        scroll.is_find_armed = true;
        scroll.user_scroll = None;
    }

    pub(super) fn disarm_find_reveal(scope: SelectionScope, cx: &mut App) {
        Self::of(scope, cx).is_find_armed = false;
    }

    pub(super) fn clear_scope(scope: SelectionScope, cx: &mut App) {
        cx.default_global::<Self>().0.remove(&scope);
    }

    pub(super) fn set_intercept(scope: SelectionScope, next: RevealIntercept, cx: &mut App) {
        Self::of(scope, cx).intercept = Some(next);
    }

    pub(super) fn drop_intercept(scope: SelectionScope, cx: &mut App) {
        Self::of(scope, cx).intercept = None;
    }

    /// Whether the restore that began at `started_at`, or any restore, was still waiting.
    pub(super) fn drop_restore(
        scope: SelectionScope,
        started_at: Option<Instant>,
        cx: &mut App,
    ) -> bool {
        let is_meant = |intercept: &mut RevealIntercept| {
            intercept.restore.is_some() && (started_at.is_none() || intercept.restore == started_at)
        };
        let intercept = &mut Self::of(scope, cx).intercept;
        intercept.take_if(is_meant).is_some()
    }

    /// Whether the reveal was one of ours, not one of Find in chat.
    pub(super) fn handle_markdown_reveal(
        scope: SelectionScope,
        handle: &ScrollHandle,
        line: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let intercept = Self::of(scope, cx).intercept.take();
        let is_ours = intercept.is_some();
        if let Some(intercept) = intercept {
            (intercept.run)(handle, line, window, cx);
        }
        is_ours
    }

    /// Whether the transcript moved.
    pub(super) fn apply_offset(
        scope: SelectionScope,
        handle: &ScrollHandle,
        kind: ScrollWriteKind,
        next_y: Pixels,
        cx: &mut App,
    ) -> bool {
        let at = handle.offset();
        let moves = Self::of(scope, cx).allows(kind) && (next_y - at.y).abs() > px(0.5);
        if moves {
            handle.set_offset(point(at.x, next_y));
        }
        moves
    }

    pub(super) fn apply_scroll_to_bottom(
        scope: SelectionScope,
        handle: &ScrollHandle,
        kind: ScrollWriteKind,
        cx: &mut App,
    ) -> bool {
        let is_allowed = Self::of(scope, cx).allows(kind);
        if is_allowed {
            handle.scroll_to_bottom();
        }
        is_allowed
    }
}

/// The offset that shows what is `moved` further down, inside the transcript's limits.
pub(super) fn offset_after(handle: &ScrollHandle, moved: Pixels) -> Pixels {
    (handle.offset().y - moved).clamp(offset_at_bottom(handle), px(0.0))
}

pub(crate) fn keep_text_in_place(
    scope: SelectionScope,
    handle: &ScrollHandle,
    grown: Pixels,
    cx: &mut App,
) {
    let (kind, y) = (
        ScrollWriteKind::WindowingCompensate,
        handle.offset().y - grown,
    );
    TranscriptScrollOwner::apply_offset(scope, handle, kind, y, cx);
}

pub(super) fn offset_at_bottom(handle: &ScrollHandle) -> Pixels {
    -handle.max_offset().y.max(px(0.0))
}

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
        TranscriptScrollOwner::of(self.scope(), cx).allows(ScrollWriteKind::ExplicitJump);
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
