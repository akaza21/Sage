use gpui::{Context, KeyDownEvent, ScrollStrategy, Window};

use super::ThreadsPage;
use super::table::Item;

impl ThreadsPage {
    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            "down" => self.select(current.map_or(0, |index| index + 1), cx),
            "up" => self.select(current.map_or(last, |index| index.saturating_sub(1)), cx),
            "pagedown" => self.select(current.unwrap_or(0) + page, cx),
            "pageup" => self.select(current.unwrap_or(0).saturating_sub(page), cx),
            "home" => self.select(0, cx),
            "end" => self.select(last, cx),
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

    pub(super) fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(last) = self.table.items.len().checked_sub(1) else {
            return;
        };
        let index = index.min(last);
        self.selected = Some(self.table.key(index).to_owned());
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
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
