//! Viewport-width reflow scroll anchoring for `ChatPane` (`W22-L4`).
//!
//! Tracks the currently visible Markdown segment (`TextViewState`) or direct scroll child
//! together with its intra-element fraction so snapping between wide (`1920 px`) and narrow
//! (`960 px`) layouts preserves the user's reading position across paragraph/table reflow.

use gpui::{App, Context, Entity, ScrollHandle, Window, point, px};

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::selectable_md::{ChatScopeSlot, SelectionScope};

const WIDTH_CHANGE_EPSILON_PX: f32 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub enum ScrollAnchorTarget {
    TextView {
        item_id: String,
        seg_idx: usize,
        intra_fraction: f32,
    },
    ScrollChild {
        child_idx: usize,
        intra_fraction: f32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResizeScrollAnchor {
    pub stable_width_px: f32,
    pub target: ScrollAnchorTarget,
}

/// Computes the clamped vertical reading fraction `[0.0, 1.0]` of `viewport_top` inside an element
/// starting at `target_top` with height `target_height`.
pub fn compute_anchor_fraction(viewport_top: f32, target_top: f32, target_height: f32) -> f32 {
    if target_height <= 1.0 {
        return 0.0;
    }
    ((viewport_top - target_top) / target_height).clamp(0.0, 1.0)
}

/// Computes the compensated `ScrollHandle` `offset.y` (in `[-max_y, 0.0]`) that aligns the
/// anchored `intra_fraction` point inside `(target_top, target_height)` back to `viewport_top`.
pub fn compute_restored_scroll_y(
    cur_offset_y: f32,
    max_y: f32,
    viewport_top: f32,
    target_top: f32,
    target_height: f32,
    intra_fraction: f32,
) -> f32 {
    let desired_y = target_top + intra_fraction.clamp(0.0, 1.0) * target_height.max(0.0);
    let delta_y = desired_y - viewport_top;
    (cur_offset_y - delta_y).clamp(-max_y.max(0.0), 0.0)
}

#[derive(Default)]
pub(super) struct ResizeScrollTracker {
    last_width_px: f32,
    last_window_w_px: f32,
    anchor: Option<ResizeScrollAnchor>,
    restore_pending: bool,
    scroll_child_count: usize,
}

impl ResizeScrollTracker {
    pub(super) fn clear(&mut self) {
        self.last_width_px = 0.0;
        self.last_window_w_px = 0.0;
        self.anchor = None;
        self.restore_pending = false;
        self.scroll_child_count = 0;
    }

    pub(super) fn set_child_count(&mut self, count: usize) {
        self.scroll_child_count = count;
    }

    /// Captures the current reading anchor when the viewport width is stable and not following bottom.
    pub(super) fn capture_if_stable(
        &mut self,
        scroll_handle: &ScrollHandle,
        slot_tag: &str,
        is_following_bottom: bool,
        cx: &App,
    ) {
        let vp = scroll_handle.bounds();
        let cur_w = f32::from(vp.size.width);
        let cur_h = f32::from(vp.size.height);
        if cur_w <= 1.0 || cur_h <= 1.0 {
            return;
        }
        if is_following_bottom {
            self.last_width_px = cur_w;
            self.anchor = None;
            self.restore_pending = false;
            return;
        }
        if self.restore_pending {
            return;
        }
        if self.last_width_px > 1.0 && (cur_w - self.last_width_px).abs() > WIDTH_CHANGE_EPSILON_PX
        {
            return;
        }
        self.last_width_px = cur_w;
        self.anchor = capture_anchor_target(scroll_handle, self.scroll_child_count, slot_tag, cx)
            .map(|target| ResizeScrollAnchor {
                stable_width_px: cur_w,
                target,
            });
    }

    /// Synchronizes width-change detection on render and schedules a post-layout scroll restore.
    pub(super) fn sync_on_render(
        &mut self,
        scroll_handle: &ScrollHandle,
        slot_tag: &str,
        is_following_bottom: bool,
        pane: &Entity<ChatPane>,
        window: &mut Window,
        cx: &App,
    ) {
        let vp = scroll_handle.bounds();
        let cur_w = f32::from(vp.size.width);
        let cur_h = f32::from(vp.size.height);
        let win_w = f32::from(window.viewport_size().width);
        if cur_w <= 1.0 || cur_h <= 1.0 {
            return;
        }
        let pane_changed = self.last_width_px > 1.0
            && (cur_w - self.last_width_px).abs() > WIDTH_CHANGE_EPSILON_PX;
        let win_changed = self.last_window_w_px > 1.0
            && (win_w - self.last_window_w_px).abs() > WIDTH_CHANGE_EPSILON_PX;
        let width_changed = pane_changed || win_changed;
        if is_following_bottom {
            self.last_width_px = cur_w;
            self.last_window_w_px = win_w;
            self.anchor = None;
            self.restore_pending = false;
            if width_changed {
                let handle = scroll_handle.clone();
                window.on_next_frame(move |window, _| {
                    handle.scroll_to_bottom();
                    window.refresh();
                });
            }
            return;
        }
        if width_changed {
            self.last_width_px = cur_w;
            self.last_window_w_px = win_w;
            if let Some(anchor) = self.anchor.clone() {
                self.restore_pending = true;
                schedule_anchor_restore(
                    scroll_handle.clone(),
                    slot_tag,
                    anchor,
                    pane.clone(),
                    window,
                );
            }
            return;
        }
        self.last_window_w_px = win_w;
        self.capture_if_stable(scroll_handle, slot_tag, false, cx);
    }

    pub(super) fn finish_restore(&mut self, settled_pane_w: f32) {
        if settled_pane_w > 1.0 {
            self.last_width_px = settled_pane_w;
        }
        self.restore_pending = false;
    }
}

fn capture_anchor_target(
    scroll_handle: &ScrollHandle,
    child_count: usize,
    slot_tag: &str,
    cx: &App,
) -> Option<ScrollAnchorTarget> {
    let vp_top = f32::from(scroll_handle.bounds().top());
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let mut best_tv: Option<(f32, String, usize, f32)> = None;
    for (item_id, seg_idx, tv) in RenderedFindRegistry::all_views_in_scope(scope, cx) {
        let b = tv.read(cx).bounds();
        let top = f32::from(b.top());
        let h = f32::from(b.size.height);
        if h <= 1.0 || top + h <= vp_top {
            continue;
        }
        let frac = compute_anchor_fraction(vp_top, top, h);
        let is_straddling = top <= vp_top;
        let better = match &best_tv {
            None => true,
            Some((best_top, _, _, _)) => {
                let best_straddles = *best_top <= vp_top;
                if is_straddling != best_straddles {
                    is_straddling
                } else if is_straddling {
                    top > *best_top
                } else {
                    top < *best_top
                }
            }
        };
        if better {
            best_tv = Some((top, item_id, seg_idx, frac));
        }
    }
    if let Some((top, ref item_id, seg_idx, intra_fraction)) = best_tv
        && top <= vp_top + 24.0
    {
        return Some(ScrollAnchorTarget::TextView {
            item_id: item_id.clone(),
            seg_idx,
            intra_fraction,
        });
    }
    for child_idx in 0..child_count {
        let Some(b) = scroll_handle.bounds_for_item(child_idx) else {
            continue;
        };
        let top = f32::from(b.top());
        let h = f32::from(b.size.height);
        if h > 1.0 && top + h > vp_top {
            let intra_fraction = compute_anchor_fraction(vp_top, top, h);
            return Some(ScrollAnchorTarget::ScrollChild {
                child_idx,
                intra_fraction,
            });
        }
    }
    best_tv.map(
        |(_, item_id, seg_idx, intra_fraction)| ScrollAnchorTarget::TextView {
            item_id,
            seg_idx,
            intra_fraction,
        },
    )
}

fn schedule_anchor_restore(
    handle: ScrollHandle,
    slot_tag: &str,
    anchor: ResizeScrollAnchor,
    pane: Entity<ChatPane>,
    window: &mut Window,
) {
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    window.on_next_frame(move |window, cx| {
        let vp_top = f32::from(handle.bounds().top());
        let max_y = f32::from(handle.max_offset().y).abs();
        let cur = handle.offset();
        let resolved = match &anchor.target {
            ScrollAnchorTarget::TextView {
                item_id,
                seg_idx,
                intra_fraction,
            } => RenderedFindRegistry::views_for_item(scope, item_id, cx)
                .into_iter()
                .find(|(idx, _)| idx == seg_idx)
                .map(|(_, tv)| {
                    let b = tv.read(cx).bounds();
                    (
                        f32::from(b.top()),
                        f32::from(b.size.height),
                        *intra_fraction,
                    )
                }),
            ScrollAnchorTarget::ScrollChild {
                child_idx,
                intra_fraction,
            } => handle.bounds_for_item(*child_idx).map(|b| {
                (
                    f32::from(b.top()),
                    f32::from(b.size.height),
                    *intra_fraction,
                )
            }),
        };
        if let Some((top, h, frac)) = resolved
            && h > 1.0
        {
            let next_y = compute_restored_scroll_y(f32::from(cur.y), max_y, vp_top, top, h, frac);
            if (next_y - f32::from(cur.y)).abs() > 0.5 {
                handle.set_offset(point(cur.x, px(next_y)));
                window.refresh();
            }
            let _ = pane.update(cx, |this, _: &mut Context<ChatPane>| {
                this.follow_bottom.sync_offset((-next_y).max(0.0));
                this.resize_anchor
                    .finish_restore(f32::from(handle.bounds().size.width));
            });
        } else {
            let _ = pane.update(cx, |this, _| {
                this.resize_anchor
                    .finish_restore(f32::from(handle.bounds().size.width));
            });
        }
    });
}
