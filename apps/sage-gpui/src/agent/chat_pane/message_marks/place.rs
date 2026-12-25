use std::ops::Range;

use gpui::{
    App, Context, Entity, IntoElement, Pixels, ScrollHandle, Size, Styled as _, canvas, px,
};
use sage_acp_store::SentMessage;

use super::MessageMarks;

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

pub(super) struct Chosen {
    item_id: String,
    arrived_at: Option<Pixels>,
}

impl MessageMarks {
    pub(in crate::agent::chat_pane) fn set_rows<'a>(
        &mut self,
        rows: impl Iterator<Item = (&'a str, usize)>,
        scroll: ScrollHandle,
    ) {
        self.scroll = scroll;
        let messages_of = |(turn_id, row)| Some((self.by_turn.get(turn_id)?.clone(), row));
        self.rows = rows.filter_map(messages_of).collect();
        self.rows.sort_unstable_by_key(|(_, row)| *row);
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

    fn is_on_its_way(&self, cx: &App) -> bool {
        let is_jumping = |pane: &super::ChatPane| {
            let jump = self.state.read(cx).pending_scroll_to_turn.as_ref();
            pane.earlier_turns.jump_anchor.is_some()
                || jump.is_some_and(|jump| jump.chat_id == self.chat_id)
        };
        let pane = self.pane.upgrade();
        self.subagent_jump.is_some() || pane.is_some_and(|pane| is_jumping(pane.read(cx)))
    }

    fn chosen_until_scrolled(&mut self, cx: &App) -> Option<usize> {
        let (offset, is_on_its_way) = (self.scroll.offset().y, self.is_on_its_way(cx));
        let chosen = self.chosen.as_mut()?;
        if is_on_its_way {
            chosen.arrived_at = None;
        } else if (*chosen.arrived_at.get_or_insert(offset) - offset).abs() > px(1.0) {
            self.chosen = None;
            return None;
        }
        let is_chosen = |sent: &SentMessage| sent.item_id == chosen.item_id;
        self.messages.iter().position(is_chosen)
    }

    fn find_place(&mut self, cx: &App) -> Place {
        let chosen = self.chosen_until_scrolled(cx);
        let (view, offset) = (self.scroll.bounds(), self.scroll.offset().y);
        let to_end = self.scroll.max_offset().y + offset;
        let is_at_end = to_end <= px(1.0);
        let pane = self.pane.upgrade().filter(|_| !self.is_subagent);
        let has_newer = |pane: &super::ChatPane| pane.earlier_turns.has_newer_unloaded();
        let mut place = Place {
            view: view.size,
            is_away_from_end: to_end > AWAY_FROM_END
                || pane.is_some_and(|pane| has_newer(pane.read(cx))),
            ..Place::default()
        };
        for (sent, row) in &self.rows {
            let Some(bounds) = self.scroll.bounds_for_item(*row) else {
                continue;
            };
            let (top, bottom) = (bounds.top() + offset, bounds.bottom() + offset);
            let has_started = top <= view.top() + SPACE_ABOVE_MESSAGE + SLACK;
            if is_at_end || has_started || place.reading.is_none() {
                place.reading = Some(sent.end - 1);
                place.is_past_start = top < view.top() - SLACK;
            }
            if top < view.bottom() && bottom > view.top() {
                if place.in_view.is_empty() {
                    place.in_view.start = sent.start;
                }
                place.in_view.end = sent.end;
            }
        }
        if chosen.is_some() {
            place.reading = chosen;
            place.is_past_start = false;
        }
        place
    }

    pub(in crate::agent::chat_pane) fn choose(
        &mut self,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<SentMessage> {
        let message = self.messages.get(ix)?.clone();
        self.chosen = Some(Chosen {
            item_id: message.item_id.clone(),
            arrived_at: None,
        });
        self.place.reading = Some(ix);
        self.place.is_past_start = false;
        cx.notify();
        Some(message)
    }

    pub(in crate::agent::chat_pane) fn previous(&self) -> Option<usize> {
        let reading = self.place.reading?;
        if self.place.is_past_start {
            Some(reading)
        } else {
            reading.checked_sub(1)
        }
    }

    pub(in crate::agent::chat_pane) fn next(&self) -> Option<usize> {
        let next = self.place.reading? + 1;
        (next < self.messages.len()).then_some(next)
    }
}
