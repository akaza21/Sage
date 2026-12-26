use gpui::{Context, KeyDownEvent, ScrollStrategy, Window, px};

use super::ThreadsPage;
use super::menus::OpenMenu;
use super::table::Item;
use crate::surface::page_menu::{anchor_under_row, asks_for_menu};
use crate::surface::peek::Peek;

impl ThreadsPage {
    pub(super) fn on_key_down(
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
        if self.menu.is_some()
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
                window.focus(&self.list_focus, cx);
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
        let last = self.table.items.len().saturating_sub(1);
        let current = self.selected_index();
        let page = self.visible.len().saturating_sub(2).max(1);
        match key {
            "/" => self
                .search
                .update(cx, |search, cx| search.focus(window, cx)),
            "down" => self.select(current.map_or(0, |index| index + 1), window, cx),
            "up" => self.select(
                current.map_or(last, |index| index.saturating_sub(1)),
                window,
                cx,
            ),
            "pagedown" => self.select(current.unwrap_or(0) + page, window, cx),
            "pageup" => self.select(current.unwrap_or(0).saturating_sub(page), window, cx),
            "home" => self.select(0, window, cx),
            "end" => self.select(last, window, cx),
            "right" | "left" => self.fold_selected(key == "right", cx),
            "enter" if self.list_focus.is_focused(window) => {
                let Some(key) = self.selected.clone() else {
                    return;
                };
                self.open_item(&key, cx);
            }
            _ => return,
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
        if self.peeked(cx).is_some() {
            if let Some(thread) = self.table.items[index].thread_opt() {
                self.peek_at(thread, window, cx);
            }
        } else {
            self.show_selected(index, cx);
        }
    }

    pub(super) fn show_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(self.table.key(index).to_owned());
        if self.board.shown {
            self.reveal_selected_card(cx);
        } else {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn open_selected_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some() || !self.list_focus.is_focused(window) {
            return false;
        }
        let Some(index) = self.selected_index() else {
            return false;
        };
        if !matches!(self.table.items[index], Item::Thread(_)) {
            return false;
        }
        self.show_selected(index, cx);
        let anchor = if self.board.shown {
            self.anchor_under_selected_card()
        } else {
            let (top, bottom) = (self.table.top_of(index), self.table.top_of(index + 1));
            Some(anchor_under_row(&self.scroll, px(bottom), px(bottom - top)))
        };
        let Some(anchor) = anchor else {
            return false;
        };
        let menu = OpenMenu::Thread {
            thread_id: self.table.key(index).to_owned(),
            anchor,
        };
        self.toggle_menu(menu, window, cx);
        true
    }

    fn fold_selected(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(item) = self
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
        if !expand && matches!(item, Item::Subagent { .. }) {
            self.selected = Some(thread_id.clone());
        }
        self.set_expanded(&thread_id, expand, cx);
    }
}
