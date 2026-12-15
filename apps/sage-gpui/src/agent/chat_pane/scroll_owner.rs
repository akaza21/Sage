//! Single scroll-position arbitrator for `ChatPane` (`S1`).
//!
//! Every programmatic transcript scroll write (`FollowBottom`, `ExplicitJump`, `FindReveal`,
//! `ResizeRestore`, `WindowingCompensate`) routes through [`TranscriptScrollOwner`]. Active user
//! wheel/drag intent always wins for [`USER_SCROLL_LOCK`], and `FindReveal` can only fire when
//! explicitly armed by a Find jump (never on stray `ProbeLine` callbacks or when Find is closed).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Global, ScrollDelta, ScrollEvent, ScrollHandle, point, px};

use super::header::FollowBottomState;
use super::selectable_md::SelectionScope;
use crate::state::ChatScrollMemory;

const USER_SCROLL_LOCK: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ScrollDirection {
    #[default]
    None,
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollWriteKind {
    ExplicitJump,
    FollowBottom,
    FindReveal,
    ResizeRestore { started_at: Instant },
    WindowingCompensate,
}

#[derive(Default)]
struct ScopeScrollState {
    last_user_scroll_at: Option<Instant>,
    last_user_scroll_dir: ScrollDirection,
    find_reveal_armed: bool,
}

#[derive(Default)]
pub(super) struct TranscriptScrollOwner {
    scopes: HashMap<SelectionScope, ScopeScrollState>,
}

impl Global for TranscriptScrollOwner {}

impl TranscriptScrollOwner {
    fn entry(scope: SelectionScope, cx: &mut App) -> &mut ScopeScrollState {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>().scopes.entry(scope).or_default()
    }

    /// Records active user wheel/trackpad scrolling so competing programmatic writers yield (`S1`).
    pub(super) fn note_user_scroll(scope: SelectionScope, ev: &ScrollEvent, cx: &mut App) {
        let dy = match ev.delta {
            ScrollDelta::Lines(pt) => pt.y,
            ScrollDelta::Pixels(pt) => f32::from(pt.y),
        };
        let dir = if dy < -0.01 {
            ScrollDirection::Down
        } else if dy > 0.01 {
            ScrollDirection::Up
        } else {
            ScrollDirection::None
        };
        let st = Self::entry(scope, cx);
        st.last_user_scroll_at = Some(Instant::now());
        if dir != ScrollDirection::None {
            st.last_user_scroll_dir = dir;
        }
        st.find_reveal_armed = false;
    }

    pub(super) fn arm_find_reveal(scope: SelectionScope, cx: &mut App) {
        let st = Self::entry(scope, cx);
        st.find_reveal_armed = true;
        st.last_user_scroll_at = None;
    }

    pub(super) fn disarm_find_reveal(scope: SelectionScope, cx: &mut App) {
        Self::entry(scope, cx).find_reveal_armed = false;
    }

    pub(super) fn clear_scope(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().scopes.remove(&scope);
        }
    }

    /// Arbitrates and applies an absolute `y` offset write on `handle`. Returns `true` if applied.
    pub(super) fn apply_offset(
        scope: SelectionScope,
        handle: &ScrollHandle,
        kind: ScrollWriteKind,
        next_y: f32,
        cx: &mut App,
    ) -> bool {
        let cur = handle.offset();
        let cur_y = f32::from(cur.y);
        let st = Self::entry(scope, cx);
        let now = Instant::now();
        let user_active = st
            .last_user_scroll_at
            .is_some_and(|t| now.saturating_duration_since(t) < USER_SCROLL_LOCK);

        let allowed = match kind {
            ScrollWriteKind::ExplicitJump => {
                st.last_user_scroll_at = None;
                true
            }
            ScrollWriteKind::FindReveal => {
                if !st.find_reveal_armed || user_active {
                    false
                } else {
                    st.find_reveal_armed = false;
                    true
                }
            }
            ScrollWriteKind::ResizeRestore { started_at } => {
                st.last_user_scroll_at.is_none_or(|t| {
                    t < started_at || now.saturating_duration_since(t) >= USER_SCROLL_LOCK
                })
            }
            ScrollWriteKind::WindowingCompensate => {
                if !user_active {
                    true
                } else {
                    match st.last_user_scroll_dir {
                        ScrollDirection::Down => next_y <= cur_y + 0.5,
                        ScrollDirection::Up => next_y >= cur_y - 0.5,
                        ScrollDirection::None => false,
                    }
                }
            }
            ScrollWriteKind::FollowBottom => {
                !(user_active && st.last_user_scroll_dir == ScrollDirection::Up)
            }
        };
        if !allowed {
            return false;
        }
        if (next_y - cur_y).abs() > 0.5 {
            handle.set_offset(point(cur.x, px(next_y)));
            true
        } else {
            false
        }
    }

    /// Arbitrates a `scroll_to_bottom()` write through the single owner (`S1`).
    pub(super) fn apply_scroll_to_bottom(
        scope: SelectionScope,
        handle: &ScrollHandle,
        kind: ScrollWriteKind,
        cx: &mut App,
    ) -> bool {
        let st = Self::entry(scope, cx);
        let now = Instant::now();
        let user_active = st
            .last_user_scroll_at
            .is_some_and(|t| now.saturating_duration_since(t) < USER_SCROLL_LOCK);
        let allowed = match kind {
            ScrollWriteKind::ExplicitJump => {
                st.last_user_scroll_at = None;
                true
            }
            ScrollWriteKind::ResizeRestore { started_at } => {
                st.last_user_scroll_at.is_none_or(|t| {
                    t < started_at || now.saturating_duration_since(t) >= USER_SCROLL_LOCK
                })
            }
            ScrollWriteKind::FollowBottom => {
                !(user_active && st.last_user_scroll_dir == ScrollDirection::Up)
            }
            ScrollWriteKind::FindReveal | ScrollWriteKind::WindowingCompensate => false,
        };
        if allowed {
            handle.scroll_to_bottom();
        }
        allowed
    }

    /// Arbitrates an explicit `scroll_to_item(index)` jump (Find user-prompt jump).
    pub(super) fn apply_scroll_to_item(
        scope: SelectionScope,
        handle: &ScrollHandle,
        index: usize,
        cx: &mut App,
    ) {
        let st = Self::entry(scope, cx);
        st.last_user_scroll_at = None;
        handle.scroll_to_item(index);
    }

    /// Consumes any queued per-chat scroll restore (from F1 Back-to-chat or F2 Subagent breadcrumb),
    /// applying it immediately and on the post-layout frame, or otherwise records the current offset.
    /// Returns `true` when a scroll restore was applied on this frame.
    pub(super) fn sync_chat_scroll_memory(
        scope: SelectionScope,
        chat_id: Option<&str>,
        handle: &ScrollHandle,
        follow_bottom: &mut FollowBottomState,
        pane: &gpui::Entity<super::ChatPane>,
        window: &mut gpui::Window,
        cx: &mut App,
    ) -> bool {
        let Some(cid) = chat_id else {
            return false;
        };
        let Some(saved) = ChatScrollMemory::take_pending_restore(cid, cx) else {
            ChatScrollMemory::record(
                cid,
                f32::from(handle.offset().y),
                follow_bottom.is_following(),
                cx,
            );
            return false;
        };
        if saved.following {
            follow_bottom.reset();
        } else {
            follow_bottom.pause();
            follow_bottom.sync_offset((-saved.scroll_y).max(0.0));
            Self::apply_offset(
                scope,
                handle,
                ScrollWriteKind::ExplicitJump,
                saved.scroll_y,
                cx,
            );
            let restore_handle = handle.clone();
            let restore_pane = pane.clone();
            let target_y = saved.scroll_y;
            let restore_cid = cid.to_owned();
            window.on_next_frame(move |_, cx| {
                Self::apply_offset(
                    scope,
                    &restore_handle,
                    ScrollWriteKind::ExplicitJump,
                    target_y,
                    cx,
                );
                restore_pane.update(cx, |this, cx| {
                    this.follow_bottom.pause();
                    this.follow_bottom.sync_offset((-target_y).max(0.0));
                    ChatScrollMemory::record(&restore_cid, target_y, false, cx);
                });
            });
        }
        true
    }
}
