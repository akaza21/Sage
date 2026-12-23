//! Keeps a File view in step with the text it shares with the view on the other side.

use std::ops::Range;

use gpui::{Action, Context, Focusable as _, Window};
use gpui_component::input::{Redo, Undo};

use super::code_tab::CodeTabView;
use super::code_tab_bar::compute_gutter_decorations;

impl CodeTabView {
    /// True until this view shows the text its document read last.
    pub(super) fn has_old_text(&self, cx: &Context<Self>) -> bool {
        let document = self.document.read(cx);
        document.loading || document.loads != self.shown_load
    }

    pub(super) fn show_loaded_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (loads, text) = {
            let document = self.document.read(cx);
            (document.loads, document.text.clone())
        };
        if loads == self.shown_load {
            return;
        }
        self.shown_load = loads;
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.apply_gutter_decorations(cx);
        self.restore_place(cx);
    }

    pub(super) fn follow_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_old_text(cx) {
            return;
        }
        let text = self.document.read(cx).text.clone();
        self.editor.update(cx, |editor, cx| {
            let shown = editor.value();
            if shown == text {
                return;
            }
            let (old, new) = changed_ranges(&shown, &text);
            let selected = editor.selected_range();
            let scroll_top = editor.scroll_y_f64();
            let moved = |offset: usize| {
                if offset >= old.end {
                    offset - old.end + new.end
                } else {
                    offset.min(new.end)
                }
            };
            editor.set_selected_range(old.clone(), cx);
            editor.replace(text[new.clone()].to_owned(), window, cx);
            if editor.value() != text {
                editor.set_value(text.clone(), window, cx);
            }
            editor.set_selected_range(moved(selected.start)..moved(selected.end), cx);
            editor.set_scroll_y_f64(scroll_top, cx);
        });
    }

    pub(super) fn apply_gutter_decorations(&self, cx: &mut Context<Self>) {
        let palette = self.state.read(cx).palette();
        let content = self.editor.read(cx).value();
        let diff = self.document.read(cx).last_diff.as_ref();
        let decorations = diff.map(|diff| compute_gutter_decorations(&content, diff, palette));
        self.gutter_decorations
            .set(decorations.unwrap_or_default(), cx);
        cx.notify();
    }

    pub(super) fn undo_in_last_edited_view(
        &mut self,
        undo: &Undo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_in_last_edited_view(undo, window, cx);
    }

    pub(super) fn redo_in_last_edited_view(
        &mut self,
        redo: &Redo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_in_last_edited_view(redo, window, cx);
    }

    /// The view that was edited last holds the steps as the person made them.
    fn run_in_last_edited_view(
        &mut self,
        action: &dyn Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        let document = self.document.read(cx);
        let state = self.state.read(cx);
        let Some(other) = document.last_edited_in.upgrade().filter(|view| {
            view.entity_id() != cx.entity_id()
                && state.is_editor_tab_drawn(self.side.other(), &document.tab_id)
        }) else {
            return;
        };
        let focus = other.read(cx).editor.focus_handle(cx);
        let action = action.boxed_clone();
        cx.stop_propagation();
        window.defer(cx, move |window, cx| {
            focus.dispatch_action(action.as_ref(), window, cx);
        });
    }
}

/// The part of `old` that differs from `new`, and what stands there in `new`.
fn changed_ranges(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let pairs = old.char_indices().zip(new.chars());
    let start = pairs
        .clone()
        .find(|((_, a), b)| a != b)
        .map_or(old.len().min(new.len()), |((index, _), _)| index);
    let same_end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (start..old.len() - same_end, start..new.len() - same_end)
}
