use std::ops::Range;

use gpui::{App, Entity, IntoElement, Pixels, ScrollHandle, Size, Styled as _, canvas, px};

use super::{ChatPane, MessageMarks};

pub(in crate::agent::chat_pane) const SPACE_ABOVE_MESSAGE: Pixels = px(32.0);
const AWAY_FROM_END: Pixels = px(120.0);
const SLACK: Pixels = px(4.0);

#[derive(Clone, Default, PartialEq)]
pub(super) struct Place {
    pub(super) view: Size<Pixels>,
    pub(super) in_view: Range<usize>,
    pub(super) reading: Option<usize>,
    pub(super) is_past_start: bool,
    pub(super) is_away_from_end: bool,
}

impl MessageMarks {
    pub(in crate::agent::chat_pane) fn set_rows(
        &mut self,
        row_of: impl Fn(&str) -> Option<usize>,
        scroll: ScrollHandle,
    ) {
        self.scroll = scroll;
        let messages = self.messages.iter().enumerate();
        let rows = messages.filter_map(|(ix, sent)| Some((ix, row_of(&sent.turn_id)?)));
        self.rows = rows.collect();
    }

    /// Placed after the messages, so that it sees where this frame put them.
    pub(in crate::agent::chat_pane) fn render_tracker(marks: Entity<Self>) -> impl IntoElement {
        let track = move |_, window: &mut gpui::Window, cx: &mut App| {
            let has_moved = marks.update(cx, |marks, cx| {
                let place = marks.find_place(cx);
                let has_moved = place != marks.place;
                marks.place = place;
                has_moved
            });
            if has_moved {
                window.on_next_frame(move |_, cx| marks.update(cx, |_, cx| cx.notify()));
            }
        };
        canvas(track, |_, (), _, _| {}).absolute().size_0()
    }

    /// The message of the last jump, until the chat is scrolled away from it.
    fn chosen_until_scrolled(&mut self, pane: Option<&ChatPane>, cx: &App) -> Option<usize> {
        let is_on_its_way = self.subagent_jump.is_some()
            || self.state.read(cx).pending_scroll_to_turn.is_some()
            || pane.is_some_and(|pane| pane.turn_window.jump_anchor.is_some());
        let offset = self.scroll.offset().y;
        let (chosen, arrived_at) = self.chosen.as_mut()?;
        if is_on_its_way {
            *arrived_at = None;
        } else if (*arrived_at.get_or_insert(offset) - offset).abs() > px(1.0) {
            self.chosen = None;
            return None;
        }
        Some(*chosen)
    }

    fn find_place(&mut self, cx: &App) -> Place {
        let pane = self.pane.upgrade().filter(|_| !self.is_subagent());
        let pane = pane.as_ref().map(|pane| pane.read(cx));
        let chosen = self.chosen_until_scrolled(pane, cx);
        let (view, offset) = (self.scroll.bounds(), self.scroll.offset().y);
        let to_end = self.scroll.max_offset().y + offset;
        let mut place = Place {
            view: view.size,
            is_away_from_end: to_end > AWAY_FROM_END
                || pane.is_some_and(|pane| pane.earlier_turns.has_newer_unloaded()),
            ..Place::default()
        };
        for (ix, row) in &self.rows {
            let Some(bounds) = self.scroll.bounds_for_item(*row) else {
                continue;
            };
            let (top, bottom) = (bounds.top() + offset, bounds.bottom() + offset);
            let has_started = top <= view.top() + SPACE_ABOVE_MESSAGE + SLACK;
            if to_end <= px(1.0) || has_started || place.reading.is_none() {
                place.reading = Some(*ix);
                place.is_past_start = top < view.top() - SLACK;
            }
            if top < view.bottom() && bottom > view.top() {
                if place.in_view.is_empty() {
                    place.in_view.start = *ix;
                }
                place.in_view.end = ix + 1;
            }
        }
        if chosen.is_some() {
            (place.reading, place.is_past_start) = (chosen, false);
        }
        place
    }

    pub(super) fn previous(&self) -> Option<usize> {
        let is_past_start = self.place.is_past_start;
        self.place.reading?.checked_sub(usize::from(!is_past_start))
    }

    pub(super) fn next(&self) -> Option<usize> {
        let next = self.place.reading? + 1;
        (next < self.messages.len()).then_some(next)
    }
}
