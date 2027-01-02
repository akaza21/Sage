use std::ops::Range;
use std::time::Instant;

use gpui::{App, Bounds, Context, Entity, Pixels, ScrollHandle, WeakEntity, Window, px};
use gpui_component::text::TextViewState;
use sage_core::text::clip_utf8;

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::scroll_owner::{RevealIntercept, ScrollWriteKind, TranscriptScrollOwner, offset_after};
use super::selection_scope::SelectionScope;

const LINE_PROBE_TOLERANCE: Pixels = px(14.0);
const MAX_LINE_PROBE_STEPS: u8 = 4;
const PROBE_LEN: usize = 12;

#[derive(Clone)]
enum AnchorPlace {
    Text { item_id: String, segment: usize },
    Row(usize),
}

/// What stands at the top of the view: a place, how much of it is above the top, and for text
/// also a line with its distance from the top.
#[derive(Clone)]
pub(super) struct ScrollAnchor {
    place: AnchorPlace,
    fraction: f32,
    line: Option<(Range<usize>, Pixels)>,
}

struct LineProbe {
    pane: WeakEntity<ChatPane>,
    anchor: ScrollAnchor,
    range: Range<usize>,
    step: u8,
}

fn fraction_above(top: Pixels, bounds: Bounds<Pixels>) -> f32 {
    if bounds.size.height <= px(1.0) {
        return 0.0;
    }
    ((top - bounds.top()) / bounds.size.height).clamp(0.0, 1.0)
}

fn probe_range(text: &str, at: usize) -> Option<Range<usize>> {
    let at = clip_utf8(text, at.min(text.len().saturating_sub(1))).len();
    let is_ink = |(_, ch): &(usize, char)| !ch.is_whitespace();
    let start = match text[at..].char_indices().find(is_ink) {
        Some((ix, _)) => at + ix,
        None => text[..at].char_indices().rfind(is_ink)?.0,
    };
    let shown = text[start..].char_indices();
    let len = shown
        .take_while(|&(ix, ch)| ch != '\n' && ix < PROBE_LEN)
        .map(|(_, ch)| ch.len_utf8())
        .sum::<usize>();
    Some(start..start + len)
}

impl ScrollAnchor {
    fn view(&self, scope: SelectionScope, cx: &App) -> Option<Entity<TextViewState>> {
        match &self.place {
            AnchorPlace::Text { item_id, segment } => {
                RenderedFindRegistry::view_of(scope, item_id, *segment, cx)
            }
            AnchorPlace::Row(_) => None,
        }
    }
}

impl LineProbe {
    fn send(self, scope: SelectionScope, view: &Entity<TextViewState>, cx: &mut App) {
        let range = self.range.clone();
        let run =
            move |handle: &ScrollHandle, line: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
                let top = handle.bounds().top();
                cx.defer(move |cx| self.go_on(scope, top, line.top() - top, cx));
            };
        let probe = RevealIntercept {
            restore: None,
            run: Box::new(run),
        };
        TranscriptScrollOwner::set_intercept(scope, probe, cx);
        view.update(cx, |view, cx| {
            let _ = view.reveal_range(range, cx);
        });
    }

    /// Looks for a line closer to the top, or keeps the line it has.
    fn go_on(mut self, scope: SelectionScope, top: Pixels, line_top: Pixels, cx: &mut App) {
        let next = self.anchor.view(scope, cx).and_then(|view| {
            let shown = view.read(cx);
            let (bounds, text) = (shown.bounds(), shown.rendered_text());
            self.anchor.fraction = fraction_above(top, bounds);
            if line_top.abs() <= LINE_PROBE_TOLERANCE
                || self.step >= MAX_LINE_PROBE_STEPS
                || bounds.size.height <= px(1.0)
            {
                return None;
            }
            let moved = -line_top / bounds.size.height * text.as_str().len() as f32;
            let at = self
                .range
                .start
                .saturating_add_signed(moved.round() as isize);
            let range = probe_range(text.as_str(), at).filter(|range| *range != self.range)?;
            Some((view, range))
        });
        if let Some((view, range)) = next {
            (self.range, self.step) = (range, self.step + 1);
            return self.send(scope, &view, cx);
        }
        self.anchor.line = Some((self.range, line_top));
        let _ = self.pane.update(cx, |pane, _| {
            if !pane.follow_bottom.is_following() {
                pane.resize_anchor.keep_line(self.anchor);
            }
        });
    }
}

fn restore_by(
    scope: SelectionScope,
    handle: &ScrollHandle,
    moved: Pixels,
    started_at: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let kind = ScrollWriteKind::ResizeRestore { started_at };
    let next_y = offset_after(handle, moved);
    if TranscriptScrollOwner::apply_offset(scope, handle, kind, next_y, cx) {
        window.refresh();
    }
}

impl ChatPane {
    fn drawn_row(&self, row: usize) -> Option<Bounds<Pixels>> {
        let mut bounds = self.scroll_handle.bounds_for_item(row)?;
        bounds.origin.y += self.scroll_handle.offset().y;
        Some(bounds)
    }

    /// The text at the top of the view, or the row there when no text is near.
    pub(super) fn reading_anchor(&self, rows: usize, cx: &App) -> Option<ScrollAnchor> {
        const NEAR_TOP: Pixels = px(24.0);
        let top = self.scroll_handle.bounds().top();
        let is_shown =
            |bounds: &Bounds<Pixels>| bounds.size.height > px(1.0) && bounds.bottom() > top;
        let texts = RenderedFindRegistry::all_views_in_scope(self.scope(), cx)
            .into_iter()
            .map(|(item_id, segment, view)| (view.read(cx).bounds(), item_id, segment))
            .filter(|(bounds, ..)| is_shown(bounds) && bounds.top() <= top + NEAR_TOP);
        let text = texts
            .min_by_key(|(bounds, ..)| (bounds.top() > top, (bounds.top() - top).abs()))
            .map(|(bounds, item_id, segment)| (AnchorPlace::Text { item_id, segment }, bounds));
        let (place, bounds) = text.or_else(|| {
            (0..rows).find_map(|row| {
                let bounds = self.drawn_row(row).filter(is_shown)?;
                Some((AnchorPlace::Row(row), bounds))
            })
        })?;
        Some(ScrollAnchor {
            place,
            fraction: fraction_above(top, bounds),
            line: None,
        })
    }

    pub(super) fn probe_line(&self, anchor: ScrollAnchor, cx: &mut Context<Self>) {
        let Some(view) = anchor.view(self.scope(), cx) else {
            return;
        };
        let text = view.read(cx).rendered_text();
        let at = (anchor.fraction * text.as_str().len() as f32).round() as usize;
        if let Some(range) = probe_range(text.as_str(), at) {
            let probe = LineProbe {
                pane: cx.weak_entity(),
                anchor,
                range,
                step: 0,
            };
            probe.send(self.scope(), &view, cx);
        }
    }

    pub(super) fn restore_anchor(
        &mut self,
        anchor: ScrollAnchor,
        started_at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.scope();
        if let Some((range, line_top)) = anchor.line.clone()
            && let Some(view) = anchor.view(scope, cx)
        {
            let pane = cx.weak_entity();
            let restore = RevealIntercept {
                restore: Some(started_at),
                run: Box::new(move |handle, line, window, cx| {
                    let moved = line.top() - handle.bounds().top() - line_top;
                    restore_by(scope, handle, moved, started_at, window, cx);
                    cx.defer(move |cx| {
                        let _ = pane.update(cx, |pane, _| pane.finish_width_restore());
                    });
                }),
            };
            TranscriptScrollOwner::set_intercept(scope, restore, cx);
            if view.update(cx, |view, cx| view.reveal_range(range, cx).is_ok()) {
                cx.on_next_frame(window, move |pane, window, cx| {
                    if TranscriptScrollOwner::drop_restore(scope, Some(started_at), cx) {
                        pane.restore_fraction(&anchor, started_at, window, cx);
                    }
                });
                window.refresh();
                return;
            }
            TranscriptScrollOwner::drop_intercept(scope, cx);
        }
        self.restore_fraction(&anchor, started_at, window, cx);
    }

    /// Used when the line is still in view, which reveals nothing, or when there is no line.
    fn restore_fraction(
        &mut self,
        anchor: &ScrollAnchor,
        started_at: Instant,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (scope, handle) = (self.scope(), &self.scroll_handle);
        let bounds = match anchor.place {
            AnchorPlace::Row(row) => self.drawn_row(row),
            AnchorPlace::Text { .. } => (anchor.view(scope, cx)).map(|view| view.read(cx).bounds()),
        };
        if let Some(bounds) = bounds.filter(|bounds| bounds.size.height > px(1.0)) {
            let place = bounds.top() + bounds.size.height * anchor.fraction;
            let moved = place - handle.bounds().top();
            restore_by(scope, handle, moved, started_at, window, cx);
        }
        self.finish_width_restore();
    }
}
