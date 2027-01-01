use std::time::Instant;

use gpui::{App, Context, IntoElement, Pixels, Styled, Window, canvas, px};

use super::ChatPane;
use super::resize_reveal::ScrollAnchor;
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner};

const MAX_RESTORE_FRAMES: u8 = 6;

/// Keeps what you read in place while the transcript gets wider or narrower.
#[derive(Default)]
pub(super) struct ResizeScrollTracker {
    width: Pixels,
    window_width: Pixels,
    scroll_y: Pixels,
    anchor: Option<ScrollAnchor>,
    restoring: Option<u8>,
    pub(super) rows: usize,
}

fn is_new_width(last: Pixels, width: Pixels) -> bool {
    last > px(1.0) && (width - last).abs() > px(2.0)
}

impl ResizeScrollTracker {
    pub(super) fn clear_anchor(&mut self) {
        self.anchor = None;
    }

    pub(super) fn is_restoring(&self) -> bool {
        self.restoring.is_some()
    }

    pub(super) fn measured_width(&self) -> Option<Pixels> {
        (self.width > px(1.0)).then_some(self.width)
    }

    pub(super) fn keep_line(&mut self, anchor: ScrollAnchor) {
        if !self.is_restoring() {
            self.anchor = Some(anchor);
        }
    }

    fn has_scrolled(&self, y: Pixels) -> bool {
        !self.is_restoring() && (y - self.scroll_y).abs() > px(0.5)
    }

    fn rest_at_bottom(&mut self, width: Pixels, scroll_y: Pixels) {
        (self.width, self.scroll_y) = (width, scroll_y);
        (self.anchor, self.restoring) = (None, None);
    }
}

impl ChatPane {
    pub(super) fn cancel_width_restore(&mut self, cx: &mut App) {
        if self.resize_anchor.restoring.take().is_some() {
            TranscriptScrollOwner::drop_restore(self.scope(), None, cx);
        }
    }

    pub(super) fn finish_width_restore(&mut self) {
        let (tracker, handle) = (&mut self.resize_anchor, &self.scroll_handle);
        let (width, scroll_y) = (handle.bounds().size.width, handle.offset().y);
        self.follow_bottom.sync_offset(-f32::from(scroll_y));
        if width > px(1.0) {
            tracker.width = width;
        }
        (tracker.scroll_y, tracker.restoring) = (scroll_y, None);
    }

    fn capture_anchor(&mut self, cx: &mut Context<Self>) {
        let (view, scroll_y) = (
            self.scroll_handle.bounds().size,
            self.scroll_handle.offset().y,
        );
        let tracker = &mut self.resize_anchor;
        if view.width <= px(1.0) || view.height <= px(1.0) {
            return;
        }
        if self.follow_bottom.is_following() {
            return tracker.rest_at_bottom(view.width, scroll_y);
        }
        if tracker.is_restoring() || is_new_width(tracker.width, view.width) {
            return;
        }
        (tracker.width, tracker.scroll_y) = (view.width, scroll_y);
        let anchor = self.reading_anchor(self.resize_anchor.rows, cx);
        self.resize_anchor.anchor.clone_from(&anchor);
        if let Some(anchor) = anchor {
            self.probe_line(anchor, cx);
        }
    }

    pub(super) fn capture_anchor_next_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resize_anchor.is_restoring() {
            return;
        }
        let pane = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = pane.update(cx, |pane, cx| {
                pane.capture_anchor(cx);
                cx.notify();
            });
        });
    }

    pub(super) fn sync_width(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (view, scroll_y) = (
            self.scroll_handle.bounds().size,
            self.scroll_handle.offset().y,
        );
        let window_width = window.viewport_size().width;
        let tracker = &mut self.resize_anchor;
        if view.width <= px(1.0) || view.height <= px(1.0) {
            return;
        }
        if is_new_width(tracker.width, view.width)
            || is_new_width(tracker.window_width, window_width)
        {
            return self.begin_width_change(view.width, window, cx);
        }
        tracker.window_width = window_width;
        if self.follow_bottom.is_following() {
            return tracker.rest_at_bottom(view.width, scroll_y);
        }
        if tracker.width <= px(1.0) {
            tracker.width = view.width;
        }
        if let Some(frames) = &mut tracker.restoring {
            *frames += 1;
            if *frames >= MAX_RESTORE_FRAMES {
                TranscriptScrollOwner::drop_intercept(self.scope(), cx);
                self.finish_width_restore();
            }
        } else if tracker.has_scrolled(scroll_y) {
            tracker.scroll_y = scroll_y;
            self.capture_anchor_next_frame(window, cx);
        }
    }

    fn begin_width_change(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let started_at = Instant::now();
        let scroll_y = self.scroll_handle.offset().y;
        let tracker = &mut self.resize_anchor;
        tracker.window_width = window.viewport_size().width;
        if self.follow_bottom.is_following() {
            tracker.rest_at_bottom(width, scroll_y);
            cx.on_next_frame(window, move |pane, window, cx| {
                let kind = ScrollWriteKind::ResizeRestore { started_at };
                let (scope, handle) = (pane.scope(), &pane.scroll_handle);
                if TranscriptScrollOwner::apply_scroll_to_bottom(scope, handle, kind, cx) {
                    window.refresh();
                }
            });
            return;
        }
        tracker.width = width;
        let anchor = tracker.anchor.take();
        let anchor = anchor.or_else(|| self.reading_anchor(self.resize_anchor.rows, cx));
        self.resize_anchor.anchor.clone_from(&anchor);
        if let Some(anchor) = anchor {
            self.resize_anchor.restoring = Some(0);
            cx.on_next_frame(window, move |pane, window, cx| {
                pane.restore_anchor(anchor, started_at, window, cx);
            });
        }
    }

    pub(super) fn render_width_probe(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (pane, handle) = (cx.weak_entity(), self.scroll_handle.clone());
        let (last_width, last_y) = (self.resize_anchor.width, self.resize_anchor.scroll_y);
        let is_restoring = self.resize_anchor.is_restoring();
        canvas(
            move |bounds, window, _| {
                let width = bounds.size.width;
                let is_new = is_new_width(last_width, width);
                let has_scrolled = !is_restoring && (handle.offset().y - last_y).abs() > px(0.5);
                if width <= px(1.0) || !(is_new || has_scrolled) {
                    return;
                }
                window.on_next_frame(move |window, cx| {
                    let _ = pane.update(cx, |pane, cx| {
                        if is_new {
                            pane.apply_probed_width(width, window, cx);
                        } else {
                            pane.apply_probed_scroll(cx);
                        }
                    });
                });
            },
            |_, (), _, _| {},
        )
        .w_full()
        .h(px(0.0))
    }

    fn apply_probed_scroll(&mut self, cx: &mut Context<Self>) {
        let has_scrolled = (self.resize_anchor).has_scrolled(self.scroll_handle.offset().y);
        if has_scrolled && !self.follow_bottom.is_following() {
            self.capture_anchor(cx);
            cx.notify();
        }
    }

    fn apply_probed_width(&mut self, probed: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let measured = self.scroll_handle.bounds().size.width;
        let width = if measured > px(1.0) { measured } else { probed };
        let last = self.resize_anchor.width;
        if last <= px(1.0) || is_new_width(last, width) {
            self.begin_width_change(width, window, cx);
        }
    }
}
