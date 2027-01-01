use gpui::{Context, KeyDownEvent, ScrollStrategy, Window};

use super::ThreadsPage;
use super::table::Item;
use crate::surface::peek::Peek;
use crate::surface::row_list::ListPage as _;
use sage_gpui_core::ui::asks_for_menu;

impl ThreadsPage {
    pub(super) fn on_page_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected_answer = if event.is_held {
            None
        } else {
            self.peek.update(cx, Peek::take_selected)
        };
        if asks_for_menu(event) && self.open_selected_menu(window, cx) {
            cx.stop_propagation();
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if self.list.menu.is_some()
            || modifiers.control
            || modifiers.alt
            || modifiers.platform
            || (modifiers.shift && !self.board.shown)
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" && cx.has_active_drag() {
            cx.stop_active_drag(window);
            cx.stop_propagation();
            return;
        }
        if self.search_focused(window, cx) {
            if key == "escape" {
                self.search
                    .update(cx, |search, cx| search.set_value("", window, cx));
                self.show_from_top(cx);
                window.focus(&self.list.focus, cx);
                cx.stop_propagation();
            }
            return;
        }
        if !modifiers.shift && self.on_peek_key(event, selected_answer, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.peek.read(cx).is_typing(window, cx) {
            return;
        }
        if self.board.shown && key != "/" {
            if self.on_board_key(event, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let page = self.visible.len().saturating_sub(2).max(1);
        match key {
            "/" => self
                .search
                .update(cx, |search, cx| search.focus(window, cx)),
            "right" | "left" => self.fold_selected(key == "right", cx),
            "enter" if self.list.focus.is_focused(window) => {
                let Some(key) = self.list.selected.clone() else {
                    return;
                };
                self.activate(&key, cx);
            }
            _ => match self.list.target_of(event, page) {
                Some(index) => self.select(index, window, cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }

    pub(super) fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.table.items.len().checked_sub(1) else {
            return;
        };
        let mut index = index.min(last);
        if matches!(self.table.items[index], Item::HostHeader { .. }) {
            let next = ((index + 1)..=last)
                .find(|&i| !matches!(self.table.items[i], Item::HostHeader { .. }))
                .or_else(|| {
                    (0..index)
                        .rev()
                        .find(|&i| !matches!(self.table.items[i], Item::HostHeader { .. }))
                });
            let Some(valid) = next else {
                return;
            };
            index = valid;
        }
        self.take_keyboard(cx);
        if self.peeked(cx).is_some() {
            if let Some(thread) = self.table.items[index].thread_opt() {
                self.peek_at(thread, window, cx);
            }
        } else {
            self.show_selected(index, cx);
        }
    }

    pub(super) fn show_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        self.list.selected = Some(self.table.key(index).to_owned());
        self.reveal(index, cx);
        cx.notify();
    }

    pub(super) fn reveal(&self, index: usize, cx: &mut Context<Self>) {
        if self.board.shown {
            self.reveal_selected_card(cx);
        } else {
            self.list
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    fn fold_selected(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(item) = self
            .list
            .selected_index()
            .and_then(|index| self.table.items.get(index))
        else {
            return;
        };
        let thread_id = self.table.threads[item.thread()]
            .row
            .thread
            .thread_id
            .clone();
        if !expand && matches!(item, Item::SideThread { .. }) {
            self.list.selected = Some(thread_id.clone());
        }
        self.set_expanded(&thread_id, expand, cx);
    }
}
