//! Shared transcript scroll ownership and windowing-compensation helpers (zero `ChatPane` coupling).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Bounds, Global, Pixels, ScrollEvent, ScrollHandle, Window, point, px};

use crate::agent_shared::selection_scope::SelectionScope;

const USER_SCROLL_LOCK: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub enum ScrollWriteKind {
    ExplicitJump,
    FollowBottom,
    FindReveal,
    ResizeRestore { started_at: Instant },
    WindowingCompensate,
}

type OnReveal = dyn FnOnce(&ScrollHandle, Bounds<Pixels>, &mut Window, &mut App);

/// Runs in place of the next reveal of a line, for a restore that began at `restore`.
pub struct RevealIntercept {
    pub restore: Option<Instant>,
    pub run: Box<OnReveal>,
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
pub struct TranscriptScrollOwner(HashMap<SelectionScope, ScopeScroll>);

impl Global for TranscriptScrollOwner {}

impl TranscriptScrollOwner {
    fn of(scope: SelectionScope, cx: &mut App) -> &mut ScopeScroll {
        cx.default_global::<Self>().0.entry(scope).or_default()
    }

    pub fn allows(scope: SelectionScope, kind: ScrollWriteKind, cx: &mut App) -> bool {
        Self::of(scope, cx).allows(kind)
    }

    pub fn note_user_scroll(scope: SelectionScope, ev: &ScrollEvent, cx: &mut App) {
        let moved = ev.delta.pixel_delta(px(1.0)).y;
        if moved.abs() > px(0.01) {
            let scroll = Self::of(scope, cx);
            scroll.user_scroll = Some((Instant::now(), moved > px(0.0)));
            scroll.is_find_armed = false;
        }
    }

    pub fn arm_find_reveal(scope: SelectionScope, cx: &mut App) {
        let scroll = Self::of(scope, cx);
        scroll.is_find_armed = true;
        scroll.user_scroll = None;
    }

    pub fn disarm_find_reveal(scope: SelectionScope, cx: &mut App) {
        Self::of(scope, cx).is_find_armed = false;
    }

    pub fn clear_scope(scope: SelectionScope, cx: &mut App) {
        cx.default_global::<Self>().0.remove(&scope);
    }

    pub fn set_intercept(scope: SelectionScope, next: RevealIntercept, cx: &mut App) {
        Self::of(scope, cx).intercept = Some(next);
    }

    pub fn drop_intercept(scope: SelectionScope, cx: &mut App) {
        Self::of(scope, cx).intercept = None;
    }

    /// Whether the restore that began at `started_at`, or any restore, was still waiting.
    pub fn drop_restore(scope: SelectionScope, started_at: Option<Instant>, cx: &mut App) -> bool {
        let is_meant = |intercept: &mut RevealIntercept| {
            intercept.restore.is_some() && (started_at.is_none() || intercept.restore == started_at)
        };
        let intercept = &mut Self::of(scope, cx).intercept;
        intercept.take_if(is_meant).is_some()
    }

    /// Whether the reveal was one of ours, not one of Find in chat.
    pub fn handle_markdown_reveal(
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
    pub fn apply_offset(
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

    pub fn apply_scroll_to_bottom(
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
pub fn offset_after(handle: &ScrollHandle, moved: Pixels) -> Pixels {
    (handle.offset().y - moved).clamp(offset_at_bottom(handle), px(0.0))
}

pub fn keep_text_in_place(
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

pub fn offset_at_bottom(handle: &ScrollHandle) -> Pixels {
    -handle.max_offset().y.max(px(0.0))
}
