//! Viewport-width reflow scroll anchoring for `ChatPane` (`W22-L4`).
//!
//! Tracks the currently visible Markdown segment (`TextViewState`) or direct scroll child
//! together with its intra-element fraction so snapping between wide (`1920 px`) and narrow
//! (`960 px`) layouts preserves the user's reading position across paragraph/table reflow.

use gpui::{App, Context, Entity, IntoElement, ScrollHandle, Styled, Window, canvas, point, px};

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::selectable_md::{ChatScopeSlot, SelectionScope};

const WIDTH_CHANGE_EPSILON_PX: f32 = 2.0;
const TOP_EDGE_PIXEL_ANCHOR_MAX_PX: f32 = 48.0;

#[derive(Clone)]
enum ScrollAnchorTarget {
    TextView {
        item_id: String,
        seg_idx: usize,
        pixel_offset: Option<f32>,
        intra_fraction: f32,
    },
    ScrollChild {
        child_idx: usize,
        intra_fraction: f32,
    },
}

fn compute_anchor_fraction(viewport_top: f32, target_top: f32, target_height: f32) -> f32 {
    if target_height <= 1.0 {
        0.0
    } else {
        ((viewport_top - target_top) / target_height).clamp(0.0, 1.0)
    }
}

fn compute_restored_scroll_y(
    cur_offset_y: f32,
    max_y: f32,
    viewport_top: f32,
    target_top: f32,
    target_height: f32,
    intra_fraction: f32,
) -> f32 {
    let desired_y = target_top + intra_fraction.clamp(0.0, 1.0) * target_height.max(0.0);
    (cur_offset_y - (desired_y - viewport_top)).clamp(-max_y.max(0.0), 0.0)
}

#[derive(Default)]
pub(super) struct ResizeScrollTracker {
    last_width_px: f32,
    last_window_w_px: f32,
    last_scroll_y: f32,
    anchor: Option<ScrollAnchorTarget>,
    restore_pending: bool,
    scroll_child_count: usize,
}

impl ResizeScrollTracker {
    pub(super) fn clear(&mut self) {
        self.last_width_px = 0.0;
        self.last_window_w_px = 0.0;
        self.last_scroll_y = 0.0;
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
        self.last_scroll_y = f32::from(scroll_handle.offset().y);
        self.anchor = capture_anchor_target(scroll_handle, self.scroll_child_count, slot_tag, cx);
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
                this.resize_anchor.capture_if_stable(
                    &this.scroll_handle,
                    this.slot.tag(),
                    this.follow_bottom.is_following(),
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
        cx: &App,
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
        let width_changed = pane_changed || win_changed;
        if is_following_bottom {
            self.last_width_px = cur_w;
            self.last_window_w_px = win_w;
            self.last_scroll_y = f32::from(scroll_handle.offset().y);
            self.anchor = None;
            self.restore_pending = false;
            if width_changed {
                let handle = scroll_handle.clone();
                window.on_next_frame(move |w, _| {
                    handle.scroll_to_bottom();
                    w.refresh();
                });
            }
            return;
        }
        if width_changed {
            if win_changed && self.anchor.is_none() {
                self.anchor =
                    capture_anchor_target(scroll_handle, self.scroll_child_count, slot_tag, cx);
            }
            self.last_width_px = cur_w;
            self.last_window_w_px = win_w;
            if let Some(anchor) = self.anchor.clone() {
                self.restore_pending = true;
                let slot_owned = slot_tag.to_owned();
                let handle = scroll_handle.clone();
                let pane = pane.clone();
                window.on_next_frame(move |window, cx| {
                    let (w, y) = restore_anchor_offset(&handle, &slot_owned, &anchor, window, cx);
                    pane.update(cx, |this, _| {
                        this.follow_bottom.sync_offset((-y).max(0.0));
                        this.resize_anchor.finish_restore(w, y);
                    });
                });
            }
            return;
        }
        if self.last_width_px <= 1.0 {
            self.last_width_px = cur_w;
        }
        self.last_window_w_px = win_w;
        let cur_scroll_y = f32::from(scroll_handle.offset().y);
        if !self.restore_pending && (cur_scroll_y - self.last_scroll_y).abs() > 0.5 {
            self.last_scroll_y = cur_scroll_y;
            self.schedule_capture_after_scroll(pane, window);
        }
    }

    pub(super) fn finish_restore(&mut self, settled_pane_w: f32, settled_scroll_y: f32) {
        if settled_pane_w > 1.0 {
            self.last_width_px = settled_pane_w;
        }
        self.last_scroll_y = settled_scroll_y;
        self.restore_pending = false;
    }

    /// Zero-height layout probe so pane width changes driven by ancestor layout restore the
    /// reading anchor even when `ChatPane::render` itself is not re-invoked after layout settles.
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
    if !width_changed {
        if !pane.resize_anchor.restore_pending
            && !is_following
            && (f32::from(pane.scroll_handle.offset().y) - pane.resize_anchor.last_scroll_y).abs()
                > 0.5
        {
            pane.resize_anchor
                .capture_if_stable(&pane.scroll_handle, pane.slot.tag(), false, cx);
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
    pane.resize_anchor.last_width_px = effective_w;
    pane.resize_anchor.last_window_w_px = f32::from(window.viewport_size().width);
    if is_following {
        pane.resize_anchor.anchor = None;
        pane.resize_anchor.restore_pending = false;
        pane.scroll_handle.scroll_to_bottom();
        window.refresh();
        return;
    }
    if let Some(anchor) = pane.resize_anchor.anchor.clone() {
        pane.resize_anchor.restore_pending = true;
        let (w, y) =
            restore_anchor_offset(&pane.scroll_handle, pane.slot.tag(), &anchor, window, cx);
        pane.follow_bottom.sync_offset((-y).max(0.0));
        pane.resize_anchor.finish_restore(w, y);
        cx.notify();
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
        let dy = vp_top - top;
        let pixel_offset = (-24.0..=TOP_EDGE_PIXEL_ANCHOR_MAX_PX)
            .contains(&dy)
            .then_some(dy);
        return Some(ScrollAnchorTarget::TextView {
            item_id: item_id.clone(),
            seg_idx,
            pixel_offset,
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
            pixel_offset: None,
            intra_fraction,
        },
    )
}

fn restore_anchor_offset(
    handle: &ScrollHandle,
    slot_tag: &str,
    target: &ScrollAnchorTarget,
    window: &mut Window,
    cx: &App,
) -> (f32, f32) {
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let vp_top = f32::from(handle.bounds().top());
    let max_y = f32::from(handle.max_offset().y).abs();
    let cur = handle.offset();
    let resolved = match target {
        ScrollAnchorTarget::TextView {
            item_id,
            seg_idx,
            pixel_offset,
            intra_fraction,
        } => RenderedFindRegistry::views_for_item(scope, item_id, cx)
            .into_iter()
            .find(|(idx, _)| idx == seg_idx)
            .map(|(_, tv)| {
                let b = tv.read(cx).bounds();
                (
                    f32::from(b.top()),
                    f32::from(b.size.height),
                    *pixel_offset,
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
                None,
                *intra_fraction,
            )
        }),
    };
    let next_y = if let Some((top, h, pixel_offset, frac)) = resolved
        && h > 1.0
    {
        let next = if let Some(px_off) = pixel_offset {
            (f32::from(cur.y) - ((top + px_off) - vp_top)).clamp(-max_y.max(0.0), 0.0)
        } else {
            compute_restored_scroll_y(f32::from(cur.y), max_y, vp_top, top, h, frac)
        };
        if (next - f32::from(cur.y)).abs() > 0.5 {
            handle.set_offset(point(cur.x, px(next)));
            window.refresh();
        }
        next
    } else {
        f32::from(cur.y)
    };
    (f32::from(handle.bounds().size.width), next_y)
}
