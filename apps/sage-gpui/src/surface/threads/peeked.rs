use gpui::{Context, Entity, KeyDownEvent, Window};

use super::ThreadsPage;
use super::table::Item;
use crate::surface::peek::{Peek, PeekEvent, PeekedThread};

impl ThreadsPage {
    pub(super) fn peeked<'a>(&self, cx: &'a Context<Self>) -> Option<&'a PeekedThread> {
        self.peek.read(cx).thread()
    }

    pub(super) fn on_peek_event(
        &mut self,
        _: &Entity<Peek>,
        event: &PeekEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PeekEvent::Step { forward } => self.step_peek(*forward, window, cx),
            PeekEvent::Close => self.close_peek(window, cx),
            PeekEvent::Used => {}
        }
        self.focus_list = true;
        cx.notify();
    }

    pub(super) fn on_peek_key(
        &mut self,
        event: &KeyDownEvent,
        selected_answer: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let open = self.peeked(cx).is_some();
        if open && key == "escape" {
            self.close_peek(window, cx);
            return true;
        }
        if self.peek.read(cx).is_typing(window, cx) {
            return false;
        }
        if open && event.is_held && key == "enter" {
            return true;
        }
        let in_list = self.list_focus.is_focused(window);
        match (key, selected_answer) {
            ("enter", Some(index)) => {
                self.peek
                    .update(cx, |peek, cx| peek.choose(index, false, cx));
            }
            ("space", _) if in_list && !event.is_held => {
                let index = self.selected_index();
                match index.map(|index| self.table.items[index].thread()) {
                    _ if open => self.close_peek(window, cx),
                    Some(thread) => self.peek_at(thread, window, cx),
                    None => return false,
                }
            }
            ("enter", _) if in_list && open => {
                self.peek.update(cx, |peek, cx| peek.open_chat(cx));
            }
            ("up" | "down", _) if open => self.step_peek(key == "down", window, cx),
            _ => match key.parse::<usize>() {
                Ok(number @ 1..=9) if open && !event.is_held => {
                    if self.state.read(cx).open_requests.numbers.counts() {
                        self.peek
                            .update(cx, |peek, cx| peek.choose(number - 1, true, cx));
                    }
                }
                _ => return false,
            },
        }
        true
    }

    pub(super) fn click_item(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.table.index_of(key);
        match index.map(|index| &self.table.items[index]) {
            Some(Item::Thread(thread)) if self.peeked(cx).is_some() => {
                self.peek_at(*thread, window, cx);
            }
            _ => self.open_item(key, cx),
        }
    }

    pub(super) fn toggle_peek(
        &mut self,
        thread_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let peeked = self.peeked(cx);
        if peeked.is_some_and(|open| open.thread_id == thread_id) {
            self.close_peek(window, cx);
        } else {
            self.show_in_peek(thread_id, window, cx);
        }
    }

    pub(super) fn show_in_peek(
        &mut self,
        thread_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_list = true;
        if let Some(index) = self.table.index_of(thread_id) {
            self.peek_at(self.table.items[index].thread(), window, cx);
        }
    }

    pub(super) fn peek_at(&mut self, thread: usize, window: &mut Window, cx: &mut Context<Self>) {
        let row = &self.table.threads[thread].row.thread;
        let next = PeekedThread {
            project_id: row.project_id.clone(),
            thread_id: row.thread_id.clone(),
        };
        let Some(index) = self.table.index_of(&next.thread_id) else {
            return;
        };
        let forward = index >= self.selected_index().unwrap_or(self.last_index);
        self.peek
            .update(cx, |peek, cx| peek.show(next, forward, window, cx));
        self.show_selected(index, cx);
        self.sync_peek_steps(cx);
    }

    fn step_peek(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(thread) = self.thread_beside_peek(forward, cx) {
            self.peek_at(thread, window, cx);
        }
    }

    pub(super) fn close_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.peeked(cx).is_none() {
            return;
        }
        self.peek.update(cx, |peek, cx| peek.close(window, cx));
        self.select_neighbor();
        self.focus_list = true;
        cx.notify();
    }

    pub(super) fn select_neighbor(&mut self) {
        if self.selected_index().is_none() {
            let last = self.table.items.len().checked_sub(1);
            self.selected = last.map(|last| self.table.key(self.last_index.min(last)).to_owned());
        }
    }

    pub(super) fn sync_peek_steps(&self, cx: &mut Context<Self>) {
        let can_step = [false, true].map(|forward| self.thread_beside_peek(forward, cx).is_some());
        self.peek
            .update(cx, |peek, cx| peek.allow_steps(can_step, cx));
    }

    fn thread_beside_peek(&self, forward: bool, cx: &Context<Self>) -> Option<usize> {
        let peeked = &self.peeked(cx)?.thread_id;
        let at = self.table.index_of(peeked);
        if let (true, Some(at)) = (self.board.shown, at) {
            let thread = self.table.items[at].thread();
            return self.board.thread_beside(thread, forward);
        }
        let item = self.table.items.get(at.unwrap_or(self.last_index));
        let thread = item.map_or(self.table.threads.len(), Item::thread);
        let beside = match (forward, at) {
            (false, _) => thread.checked_sub(1)?,
            (true, Some(_)) => thread + 1,
            (true, None) => thread,
        };
        (beside < self.table.threads.len()).then_some(beside)
    }
}
