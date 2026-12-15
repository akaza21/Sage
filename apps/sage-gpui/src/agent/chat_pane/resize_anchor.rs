//! Viewport-width reflow scroll anchoring for `ChatPane` (`W22-L4`, `V4`).
//!
//! Keeps ordinary Markdown prose as one unsplit `TextView` (pixel-identical layout) and delegates
//! line-level `TextView::on_reveal` probing and post-resize restoration to `resize_reveal.rs`.

use gpui::{App, Context, Entity, IntoElement, ScrollHandle, Styled, Window, canvas, px};
use gpui_component::text::TextViewState;

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::resize_reveal::{
    RevealIntercept, ScrollAnchorTarget, anchor_fraction, pick_probe_range, set_reveal_intercept,
    trigger_anchor_restore,
};
use super::selectable_md::{ChatScopeSlot, SelectionScope};

pub(super) use super::resize_reveal::{clear_reveal_intercept, handle_markdown_reveal};

const WIDTH_CHANGE_EPSILON_PX: f32 = 2.0;

struct WidthChangeCtx<'a> {
    effective_w: f32,
    win_w: f32,
    allow_late_capture: bool,
    is_following_bottom: bool,
    scroll_handle: &'a ScrollHandle,
    slot_tag: &'a str,
    pane: &'a Entity<ChatPane>,
}

#[derive(Default)]
pub(super) struct ResizeScrollTracker {
    last_width_px: f32,
    last_window_w_px: f32,
    last_scroll_y: f32,
    anchor: Option<ScrollAnchorTarget>,
    restore_pending: bool,
    restore_seq: u64,
    restore_frames: u8,
    scroll_child_count: usize,
}

impl ResizeScrollTracker {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_restore_pending(&self) -> bool {
        self.restore_pending
    }

    pub(super) fn set_child_count(&mut self, count: usize) {
        self.scroll_child_count = count;
    }

    pub(super) fn commit_line_anchor(
        &mut self,
        is_following_bottom: bool,
        target: ScrollAnchorTarget,
    ) {
        if !is_following_bottom && !self.restore_pending {
            self.anchor = Some(target);
        }
    }

    /// Captures the current reading anchor when viewport width is stable and not following bottom.
    pub(super) fn capture_if_stable(
        &mut self,
        scroll_handle: &ScrollHandle,
        slot_tag: &str,
        is_following_bottom: bool,
        pane: &Entity<ChatPane>,
        cx: &mut App,
    ) {
        let vp = scroll_handle.bounds();
        let (cur_w, cur_h) = (f32::from(vp.size.width), f32::from(vp.size.height));
        if cur_w <= 1.0 || cur_h <= 1.0 {
            return;
        }
        if is_following_bottom {
            self.last_width_px = cur_w;
            self.anchor = None;
            self.restore_pending = false;
            return;
        }
        if self.restore_pending
            || (self.last_width_px > 1.0
                && (cur_w - self.last_width_px).abs() > WIDTH_CHANGE_EPSILON_PX)
        {
            return;
        }
        self.last_width_px = cur_w;
        self.last_scroll_y = f32::from(scroll_handle.offset().y);
        let (fallback, probe_candidate) =
            capture_anchor_target(scroll_handle, self.scroll_child_count, slot_tag, cx);
        self.anchor = fallback;
        if let Some((item_id, seg_idx, tv, est_byte)) = probe_candidate {
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
            let rendered = tv.read(cx).rendered_text();
            if let Some(range) = pick_probe_range(rendered.as_str(), est_byte) {
                set_reveal_intercept(
                    scope,
                    RevealIntercept::ProbeLine {
                        pane: pane.downgrade(),
                        item_id,
                        seg_idx,
                        range: range.clone(),
                        step: 0,
                    },
                    cx,
                );
                tv.update(cx, |s, cx| {
                    let _ = s.reveal_range(range, cx);
                });
            }
        }
    }

    pub(super) fn schedule_capture_after_scroll(
        &mut self,
        pane: &Entity<ChatPane>,
        window: &mut Window,
    ) {
        if self.restore_pending {
            return;
        }
        let weak = pane.downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                let pane_ent = cx.entity();
                this.resize_anchor.capture_if_stable(
                    &this.scroll_handle,
                    this.slot.tag(),
                    this.follow_bottom.is_following(),
                    &pane_ent,
                    cx,
                );
                cx.notify();
            });
        });
    }

    pub(super) fn sync_on_render(
        &mut self,
        scroll_handle: &ScrollHandle,
        slot_tag: &str,
        is_following_bottom: bool,
        pane: &Entity<ChatPane>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let vp = scroll_handle.bounds();
        let (cur_w, cur_h, win_w) = (
            f32::from(vp.size.width),
            f32::from(vp.size.height),
            f32::from(window.viewport_size().width),
        );
        if cur_w <= 1.0 || cur_h <= 1.0 {
            return;
        }
        let pane_changed = self.last_width_px > 1.0
            && (cur_w - self.last_width_px).abs() > WIDTH_CHANGE_EPSILON_PX;
        let win_changed = self.last_window_w_px > 1.0
            && (win_w - self.last_window_w_px).abs() > WIDTH_CHANGE_EPSILON_PX;
        if pane_changed || win_changed {
            self.begin_width_change(
                WidthChangeCtx {
                    effective_w: cur_w,
                    win_w,
                    allow_late_capture: win_changed,
                    is_following_bottom,
                    scroll_handle,
                    slot_tag,
                    pane,
                },
                window,
                cx,
            );
            return;
        }
        if is_following_bottom {
            self.last_width_px = cur_w;
            self.last_window_w_px = win_w;
            self.last_scroll_y = f32::from(scroll_handle.offset().y);
            self.anchor = None;
            self.restore_pending = false;
            self.restore_frames = 0;
            return;
        }
        if self.last_width_px <= 1.0 {
            self.last_width_px = cur_w;
        }
        self.last_window_w_px = win_w;
        let cur_scroll_y = f32::from(scroll_handle.offset().y);
        if self.restore_pending {
            self.restore_frames = self.restore_frames.saturating_add(1);
            if self.restore_frames >= 2 {
                let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
                clear_reveal_intercept(scope, cx);
                self.finish_restore(cur_w, cur_scroll_y);
            }
            return;
        }
        if (cur_scroll_y - self.last_scroll_y).abs() > 0.5 {
            self.last_scroll_y = cur_scroll_y;
            self.schedule_capture_after_scroll(pane, window);
        }
    }

    fn begin_width_change(&mut self, ctx: WidthChangeCtx<'_>, window: &mut Window, cx: &App) {
        if ctx.is_following_bottom {
            self.last_width_px = ctx.effective_w;
            self.last_window_w_px = ctx.win_w;
            self.last_scroll_y = f32::from(ctx.scroll_handle.offset().y);
            self.anchor = None;
            self.restore_pending = false;
            let handle = ctx.scroll_handle.clone();
            window.on_next_frame(move |w, _| {
                handle.scroll_to_bottom();
                w.refresh();
            });
            return;
        }
        if ctx.allow_late_capture && self.anchor.is_none() {
            self.anchor =
                capture_anchor_target(ctx.scroll_handle, self.scroll_child_count, ctx.slot_tag, cx)
                    .0;
        }
        self.last_width_px = ctx.effective_w;
        self.last_window_w_px = ctx.win_w;
        if let Some(anchor) = self.anchor.clone() {
            self.restore_pending = true;
            self.restore_frames = 0;
            self.restore_seq = self.restore_seq.wrapping_add(1);
            let restore_seq = self.restore_seq;
            let slot_owned = ctx.slot_tag.to_owned();
            let handle = ctx.scroll_handle.clone();
            let pane = ctx.pane.clone();
            window.on_next_frame(move |window, cx| {
                trigger_anchor_restore(
                    &pane,
                    &handle,
                    &slot_owned,
                    &anchor,
                    restore_seq,
                    window,
                    cx,
                );
            });
        }
    }

    pub(super) fn finish_restore(&mut self, settled_pane_w: f32, settled_scroll_y: f32) {
        if settled_pane_w > 1.0 {
            self.last_width_px = settled_pane_w;
        }
        self.last_scroll_y = settled_scroll_y;
        self.restore_pending = false;
        self.restore_frames = 0;
    }

    pub(super) fn render_width_probe(
        &self,
        pane: Entity<ChatPane>,
        scroll_handle: ScrollHandle,
    ) -> impl IntoElement {
        let (last_w, last_y, pending) =
            (self.last_width_px, self.last_scroll_y, self.restore_pending);
        canvas(
            move |bounds, window, _| {
                let cur_w = f32::from(bounds.size.width);
                if cur_w <= 1.0 {
                    return;
                }
                let width_changed =
                    last_w > 1.0 && (cur_w - last_w).abs() > WIDTH_CHANGE_EPSILON_PX;
                let scroll_changed =
                    !pending && (f32::from(scroll_handle.offset().y) - last_y).abs() > 0.5;
                if !width_changed && !scroll_changed {
                    return;
                }
                let weak = pane.downgrade();
                window.on_next_frame(move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        apply_probe_update(this, cur_w, width_changed, window, cx);
                    });
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h(px(0.0))
    }
}

fn apply_probe_update(
    pane: &mut ChatPane,
    probed_w: f32,
    width_changed: bool,
    window: &mut Window,
    cx: &mut Context<ChatPane>,
) {
    let is_following = pane.follow_bottom.is_following();
    let pane_ent = cx.entity();
    if !width_changed {
        if !pane.resize_anchor.restore_pending
            && !is_following
            && (f32::from(pane.scroll_handle.offset().y) - pane.resize_anchor.last_scroll_y).abs()
                > 0.5
        {
            pane.resize_anchor.capture_if_stable(
                &pane.scroll_handle,
                pane.slot.tag(),
                false,
                &pane_ent,
                cx,
            );
            cx.notify();
        }
        return;
    }
    let pane_w = f32::from(pane.scroll_handle.bounds().size.width);
    let effective_w = if pane_w > 1.0 { pane_w } else { probed_w };
    if pane.resize_anchor.last_width_px > 1.0
        && (effective_w - pane.resize_anchor.last_width_px).abs() <= WIDTH_CHANGE_EPSILON_PX
    {
        return;
    }
    let win_w = f32::from(window.viewport_size().width);
    pane.resize_anchor.begin_width_change(
        WidthChangeCtx {
            effective_w,
            win_w,
            allow_late_capture: false,
            is_following_bottom: is_following,
            scroll_handle: &pane.scroll_handle,
            slot_tag: pane.slot.tag(),
            pane: &pane_ent,
        },
        window,
        cx,
    );
}

type ProbeCandidate = (String, usize, Entity<TextViewState>, usize);

fn capture_anchor_target(
    scroll_handle: &ScrollHandle,
    child_count: usize,
    slot_tag: &str,
    cx: &App,
) -> (Option<ScrollAnchorTarget>, Option<ProbeCandidate>) {
    let vp_top = f32::from(scroll_handle.bounds().top());
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let mut best_tv: Option<(f32, String, usize, f32, Entity<TextViewState>)> = None;
    for (item_id, seg_idx, tv) in RenderedFindRegistry::all_views_in_scope(scope, cx) {
        let b = tv.read(cx).bounds();
        let (top, h) = (f32::from(b.top()), f32::from(b.size.height));
        if h <= 1.0 || top + h <= vp_top {
            continue;
        }
        let frac = anchor_fraction(vp_top, top, h);
        let straddles = top <= vp_top;
        let better = best_tv.as_ref().is_none_or(|(best_top, ..)| {
            let best_straddles = *best_top <= vp_top;
            if straddles != best_straddles {
                straddles
            } else if straddles {
                top > *best_top
            } else {
                top < *best_top
            }
        });
        if better {
            best_tv = Some((top, item_id, seg_idx, frac, tv));
        }
    }
    if let Some((top, item_id, seg_idx, intra_fraction, tv)) = best_tv
        && top <= vp_top + 24.0
    {
        let rendered_len = tv.read(cx).rendered_text().len();
        let est_byte = ((intra_fraction * rendered_len as f32).round() as usize)
            .min(rendered_len.saturating_sub(1));
        return (
            Some(ScrollAnchorTarget::TextView {
                item_id: item_id.clone(),
                seg_idx,
                intra_fraction,
            }),
            (rendered_len > 0).then_some((item_id, seg_idx, tv, est_byte)),
        );
    }
    for child_idx in 0..child_count {
        if let Some(b) = scroll_handle.bounds_for_item(child_idx) {
            let (top, h) = (f32::from(b.top()), f32::from(b.size.height));
            if h > 1.0 && top + h > vp_top {
                return (
                    Some(ScrollAnchorTarget::ScrollChild {
                        child_idx,
                        intra_fraction: anchor_fraction(vp_top, top, h),
                    }),
                    None,
                );
            }
        }
    }
    (None, None)
}
