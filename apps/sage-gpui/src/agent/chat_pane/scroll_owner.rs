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
use super::selectable_md::{ChatScopeSlot, SelectionScope};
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

    /// Records active vertical user wheel/trackpad scrolling so competing programmatic writers
    /// yield (`S1`). Pure horizontal gestures (`dy == 0`, e.g. Shift+wheel over wide diagrams)
    /// do not stamp vertical scroll lock.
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
            return;
        };
        let st = Self::entry(scope, cx);
        st.last_user_scroll_at = Some(Instant::now());
        st.last_user_scroll_dir = dir;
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
            // Windowing compensation keeps the same content visually anchored when turns are
            // prepended or evicted above the viewport; it must always apply even during active
            // user scrolling (which is what triggers pagination).
            ScrollWriteKind::WindowingCompensate => true,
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

    /// Consumes any queued `"Jump to message"` request for `chat_id` (`AR1`/`L5`/`P3-10`):
    /// - If the target turn lives on an unloaded earlier page, triggers `load_earlier_turns` and
    ///   keeps the jump queued until that page lands.
    /// - Scrolls the turn into view, then on the next layout frame aligns the exact target
    ///   diagram/plan item bounds comfortably inside the viewport (`L5`).
    pub(super) fn consume_pending_scroll_to_turn(
        pane_ref: &mut super::ChatPane,
        chat_id: Option<&str>,
        scope: SelectionScope,
        pane: &gpui::Entity<super::ChatPane>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<super::ChatPane>,
    ) -> bool {
        let Some(cid) = chat_id else {
            return false;
        };
        let (target_idx, item_anchor, load_more) = {
            let s = pane_ref.state.read(cx);
            let Some(jump) = s
                .pending_scroll_to_turn
                .as_ref()
                .filter(|j| j.chat_id == cid)
            else {
                return false;
            };
            let idx = s.chat_pages.get(cid).and_then(|chat| {
                let offset = usize::from(pane_ref.earlier_turns.has_load_button(&chat.page));
                let turns = pane_ref.earlier_turns.chronological_turns(chat);
                turns
                    .iter()
                    .position(|(_, p, _)| p.id.as_str() == jump.turn_id)
                    .map(|i| {
                        super::folded_attempts::row_of_turn(&turns, i, s.transcript_display)
                            + offset
                    })
            });
            let more = if idx.is_none()
                && !pane_ref.earlier_turns.loading
                && pane_ref.earlier_turns.load_error.is_none()
                && pane_ref.earlier_turns.jump_autoload_attempts < 12
            {
                s.chat_pages.get(cid).and_then(|chat| {
                    let cursor = pane_ref.earlier_turns.effective_next_cursor(&chat.page)?;
                    let pid = chat.page.project_id.as_str().to_owned();
                    Some((pid, cursor))
                })
            } else {
                None
            };
            (idx, jump.item_anchor_id.clone(), more)
        };
        if let Some((pid, cursor)) = load_more {
            pane_ref.earlier_turns.jump_autoload_attempts = pane_ref
                .earlier_turns
                .jump_autoload_attempts
                .saturating_add(1);
            pane_ref.load_earlier_turns(pid, cid.to_owned(), cursor, cx);
            return false;
        }
        if target_idx.is_none() && pane_ref.earlier_turns.loading {
            return false;
        }
        pane_ref.earlier_turns.jump_autoload_attempts = 0;
        pane_ref
            .state
            .update(cx, |s, _| s.pending_scroll_to_turn = None);
        let Some(item_idx) = target_idx else {
            return false;
        };
        pane_ref.follow_bottom.pause();
        pane_ref.resize_anchor.clear_anchor();
        Self::apply_scroll_to_item(scope, &pane_ref.scroll_handle, item_idx, cx);
        pane_ref.scroll_handle.scroll_to_top_of_item(item_idx);
        if let Some(anchor_id) = item_anchor {
            let cell = std::rc::Rc::new(std::cell::Cell::new(None));
            pane_ref.pending_jump_anchor = Some((anchor_id, cell.clone()));
            let handle = pane_ref.scroll_handle.clone();
            let pane_ent = pane.clone();
            window.on_next_frame(move |window, cx| {
                let apply_align = move |cell: &std::cell::Cell<
                    Option<gpui::Bounds<gpui::Pixels>>,
                >,
                                        handle: &ScrollHandle,
                                        cx: &mut App|
                      -> bool {
                    let Some(item_b) = cell.get() else {
                        return false;
                    };
                    let vp = handle.bounds();
                    if f32::from(vp.size.height) <= 1.0 {
                        return false;
                    }
                    let cur_y = f32::from(handle.offset().y);
                    let max_y = f32::from(handle.max_offset().y).max(0.0);
                    let desired_top = f32::from(vp.origin.y) + 32.0;
                    let delta = f32::from(item_b.origin.y) - desired_top;
                    let next_y = (cur_y - delta).clamp(-max_y, 0.0);
                    Self::apply_offset(scope, handle, ScrollWriteKind::ExplicitJump, next_y, cx);
                    true
                };
                if apply_align(&cell, &handle, cx) {
                    pane_ent.update(cx, |this, cx| {
                        this.pending_jump_anchor = None;
                        cx.notify();
                    });
                } else {
                    let cell2 = cell.clone();
                    let handle2 = handle.clone();
                    let pane2 = pane_ent.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = apply_align(&cell2, &handle2, cx);
                        pane2.update(cx, |this, cx| {
                            this.pending_jump_anchor = None;
                            cx.notify();
                        });
                    });
                }
            });
        }
        true
    }

    /// Handles `PageUp` / `PageDown` / `Home` / `End` when the transcript is focused (`L4`).
    pub(super) fn handle_transcript_scroll_key(
        pane: &mut super::ChatPane,
        ev: &gpui::KeyDownEvent,
        cx: &mut gpui::Context<super::ChatPane>,
    ) -> bool {
        if ev.keystroke.modifiers.control
            || ev.keystroke.modifiers.alt
            || ev.keystroke.modifiers.platform
            || pane.selection.composer.is_some()
            || pane.state.read(cx).overlay.is_some()
            || !matches!(
                ev.keystroke.key.as_str(),
                "pageup" | "pagedown" | "home" | "end"
            )
        {
            return false;
        }
        let cur_y = f32::from(pane.scroll_handle.offset().y);
        let max_y = f32::from(pane.scroll_handle.max_offset().y).max(0.0);
        let step =
            (f32::from(pane.scroll_handle.bounds().size.height).max(240.0) * 0.85).max(160.0);
        let next_y = match ev.keystroke.key.as_str() {
            "pageup" => (cur_y + step).min(0.0),
            "pagedown" => (cur_y - step).max(-max_y),
            "home" => 0.0,
            _ => -max_y,
        };
        pane.scroll_by_key(next_y, cx);
        if ev.keystroke.key == "end" {
            pane.follow_bottom.reset();
        }
        cx.stop_propagation();
        true
    }
}

impl super::ChatPane {
    pub(super) fn scroll_by_key(&mut self, next_y: f32, cx: &mut gpui::Context<Self>) {
        self.follow_bottom.pause();
        self.resize_anchor.clear_anchor();
        TranscriptScrollOwner::apply_offset(
            SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag())),
            &self.scroll_handle,
            ScrollWriteKind::ExplicitJump,
            next_y,
            cx,
        );
        cx.notify();
    }
}
