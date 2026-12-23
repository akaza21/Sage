use gpui::{Context, KeyDownEvent, ListOffset, ScrollStrategy, Window, px};

use super::super::ThreadsPage;

impl ThreadsPage {
    pub(in super::super) fn on_board_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let Some((lane, card)) = self.selected_card() else {
            let first = self.board.lanes.iter().position(|l| !l.threads.is_empty());
            let starts = matches!(key, "down" | "up" | "left" | "right" | "home" | "end");
            if let (true, Some(lane)) = (starts, first) {
                self.select_card(lane, 0, window, cx);
            }
            return starts;
        };
        if event.keystroke.modifiers.shift {
            let to = match key {
                "right" => lane + 1..self.board.lanes.len(),
                "left" => 0..lane,
                _ => return false,
            };
            let id = self.board.lanes[lane].ids[card].clone();
            let thread = &self.table.threads[self.board.lanes[lane].threads[card]];
            let destination = self.board.destination(thread);
            if let Some(destination) = destination.filter(|lane| to.contains(lane)) {
                let to = self.board.lanes[destination].key.clone();
                self.move_card(&id, &to, cx);
            }
            return true;
        }
        let has_cards = |lane: &usize| !self.board.lanes[*lane].threads.is_empty();
        match key {
            "down" => self.select_card(lane, card + 1, window, cx),
            "up" => self.select_card(lane, card.saturating_sub(1), window, cx),
            "home" => self.select_card(lane, 0, window, cx),
            "end" => self.select_card(lane, usize::MAX, window, cx),
            "right" => {
                let next = (lane + 1..self.board.lanes.len()).find(has_cards);
                self.select_card(next.unwrap_or(lane), card, window, cx);
            }
            "left" => {
                let previous = (0..lane).rev().find(has_cards);
                self.select_card(previous.unwrap_or(lane), card, window, cx);
            }
            "enter" if self.list_focus.is_focused(window) => {
                let id = self.board.lanes[lane].ids[card].clone();
                self.open_item(&id, cx);
            }
            _ => return false,
        }
        true
    }

    fn select_card(
        &mut self,
        lane: usize,
        card: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = &self.board.lanes[lane].ids;
        let Some(last) = ids.len().checked_sub(1) else {
            return;
        };
        if let Some(index) = self.table.index_of(&ids[card.min(last)]) {
            self.select(index, window, cx);
        }
        self.focus_list = true;
    }

    pub(in super::super) fn reveal_selected_card(&self, cx: &mut Context<Self>) {
        let Some((lane, card)) = self.selected_card() else {
            return;
        };
        let cards = &self.board.lanes[lane].cards;
        if cards.bounds_for_item(card).is_some() {
            cards.scroll_to_reveal_item(card);
        } else {
            cards.scroll_to(ListOffset {
                item_ix: card,
                offset_in_item: px(0.0),
            });
        }
        self.board
            .scroll
            .scroll_to_item(lane, ScrollStrategy::Nearest);
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, Self::sync);
        });
        cx.notify();
    }
}
