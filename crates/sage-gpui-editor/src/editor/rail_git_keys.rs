use std::cell::{Cell, RefCell};

use gpui::{
    App, ClickEvent, Context, Div, FocusHandle, Focusable as _, KeyDownEvent, ScrollHandle,
    Stateful, Window, prelude::*,
};

use sage_gpui_core::popover::{BoundsCell, bounds_tracker};

use super::rail::EditorRail;

pub(super) struct ChangeList {
    pub(super) scroll: ScrollHandle,
    focus: FocusHandle,
    selected: Option<String>,
    shown: RefCell<Vec<String>>,
    shown_before: RefCell<Vec<String>>,
    pub(super) selected_bounds: BoundsCell,
    first_repository: RefCell<Option<String>>,
    takes_keyboard: Cell<bool>,
    scrolls_to_selected: Cell<bool>,
}

impl ChangeList {
    pub(super) fn new(cx: &mut Context<EditorRail>) -> Self {
        Self {
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            selected: None,
            shown: RefCell::default(),
            shown_before: RefCell::default(),
            selected_bounds: BoundsCell::default(),
            first_repository: RefCell::default(),
            takes_keyboard: Cell::default(),
            scrolls_to_selected: Cell::default(),
        }
    }

    pub(super) fn begin(&self) {
        self.shown.swap(&self.shown_before);
        self.shown.borrow_mut().clear();
        self.first_repository.take();
    }

    pub(super) fn show_repository(&self, root_id: &str) {
        (self.first_repository.borrow_mut()).get_or_insert_with(|| root_id.to_owned());
    }

    pub(super) fn follow_keys(
        &self,
        row: Stateful<Div>,
        id: &str,
        cx: &mut Context<EditorRail>,
    ) -> Stateful<Div> {
        self.shown.borrow_mut().push(id.to_owned());
        let id = id.to_owned();
        row.when(self.selected.as_ref() == Some(&id), |row| {
            row.track_focus(&self.focus)
                .child(bounds_tracker(self.selected_bounds.clone()))
        })
        .on_key_down(cx.listener(move |rail, event: &KeyDownEvent, window, cx| {
            if !event.keystroke.modifiers.modified()
                && rail.git.list.step(&id, &event.keystroke.key)
            {
                window.focus(&rail.git.list.focus, cx);
                cx.stop_propagation();
                cx.notify();
            }
        }))
    }

    pub(super) fn row_with_keyboard(&self, window: &Window, cx: &App) -> Option<&str> {
        let is_inside = window.last_input_was_keyboard() && self.focus.contains_focused(window, cx);
        self.selected.as_deref().filter(|_| is_inside)
    }

    fn step(&mut self, from: &str, key: &str) -> bool {
        let shown = self.shown.get_mut();
        let Some(at) = shown.iter().position(|id| id == from) else {
            return false;
        };
        let last = shown.len() - 1;
        let to = match key {
            "down" => (at + 1).min(last),
            "up" => at.saturating_sub(1),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        let to = shown[to].clone();
        self.scroll_to(to);
        true
    }

    pub(super) fn scroll_to(&mut self, id: String) {
        self.selected = Some(id);
        self.scrolls_to_selected.set(true);
    }

    pub(super) fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<EditorRail>) {
        self.selected = Some(id.to_owned());
        window.focus(&self.focus, cx);
    }

    pub(super) fn select_by_keyboard(
        &mut self,
        id: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        if event.is_keyboard() {
            self.select(id, window, cx);
        }
    }

    fn scroll_to_selected(&self) -> bool {
        let Some(row) = self.selected_bounds.get() else {
            return false;
        };
        let list = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        if row.top() < list.top() {
            offset.y += list.top() - row.top();
        } else if row.bottom() > list.bottom() {
            offset.y -= row.bottom() - list.bottom();
        } else {
            return false;
        }
        self.scroll.set_offset(offset);
        true
    }
}

impl EditorRail {
    pub(super) fn focus_changes(&mut self, cx: &mut Context<EditorRail>) {
        self.git.changes_open = true;
        self.git.list.takes_keyboard.set(true);
        cx.notify();
    }

    pub(super) fn settle_list(&self, window: &mut Window, cx: &mut Context<EditorRail>) {
        let list = &self.git.list;
        let lost_row = list.focus.is_focused(window)
            && !(list.selected.as_ref()).is_some_and(|id| list.shown.borrow().contains(id));
        let takes_keyboard = list.takes_keyboard.take() || lost_row;
        let scrolls = list.scrolls_to_selected.take();
        if !takes_keyboard && !scrolls {
            return;
        }
        cx.defer_in(window, move |rail, window, cx| {
            if takes_keyboard {
                rail.give_list_keyboard(window, cx);
            } else if rail.git.list.scroll_to_selected() {
                cx.notify();
            }
        });
    }

    fn give_list_keyboard(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        let list = &mut self.git.list;
        let (shown, before) = (list.shown.get_mut(), list.shown_before.get_mut());
        let at = before
            .iter()
            .position(|id| Some(id) == list.selected.as_ref());
        let (above, below) = before.split_at(at.unwrap_or(0));
        let nearest = below.iter().chain(above.iter().rev());
        let mut kept = list.selected.iter().chain(nearest);
        let kept = kept.find(|id| shown.contains(id));
        list.selected = kept.or(shown.first()).cloned();
        if list.selected.is_some() {
            list.scrolls_to_selected.set(true);
            window.focus(&list.focus, cx);
        } else if let Some(commit_box) = (list.first_repository.get_mut().as_ref())
            .and_then(|root_id| self.git.commit_boxes.get(root_id))
        {
            window.focus(&commit_box.message.focus_handle(cx), cx);
        }
        cx.notify();
    }
}
