use std::ops::Range;

use gpui::{Action, Context, Focusable as _, Window};
use gpui_component::input::{EditorState, Enter, Redo, Undo};

use super::code_tab::CodeTabView;

impl CodeTabView {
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
        let read_again = std::mem::replace(&mut self.shown_load, loads) > 0;
        self.match_decorations.set(Vec::new(), cx);
        self.cursor_marks.set(Vec::new(), cx);
        self.editor.update(cx, |editor, cx| {
            let (shown, text_now) = (editor.value(), text.clone());
            let (old, new) = changed_ranges(&shown, &text);
            let (selected, reversed) = (editor.selected_range(), editor.is_selection_reversed());
            let (scroll_top, first) = (editor.scroll_y_f64(), first_line(editor, &shown));
            editor.set_value(text, window, cx);
            if read_again {
                let place = |offset| same_line_and_column(offset, &shown, &old, &text_now, &new);
                let selected = place(selected.start)..place(selected.end);
                editor.set_selected_range_with_direction(selected, reversed, cx);
                let first = first.map(|(start, row)| (place(start), row));
                editor.set_scroll_y_f64(scroll_top - moved_by(editor, first, &text_now), cx);
            }
        });
        self.apply_gutter_decorations(cx);
        self.restore_place(cx);
        self.sync_cursor_position(self.editor.clone(), cx);
        self.mark_around_cursor_soon(cx);
        self.find.update(cx, |find, cx| find.text_changed(cx));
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
            let (selected, reversed) = (editor.selected_range(), editor.is_selection_reversed());
            let (scroll_top, first) = (editor.scroll_y_f64(), first_line(editor, &shown));
            editor.set_selected_range(old.clone(), cx);
            editor.replace(text[new.clone()].to_owned(), window, cx);
            if editor.value() != text {
                editor.set_value(text.clone(), window, cx);
            }
            let place = |offset| same_line_and_column(offset, &shown, &old, &text, &new);
            let selected = place(selected.start)..place(selected.end);
            editor.set_selected_range_with_direction(selected, reversed, cx);
            let first = first.map(|(start, row)| (place(start), row));
            editor.set_scroll_y_f64(scroll_top - moved_by(editor, first, &text), cx);
        });
    }

    pub(super) fn keep_line_ending_on_enter(
        &mut self,
        _: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document.read(cx).doc_line_ending != "mixed" {
            return;
        }
        let before = self.editor.read(cx).value();
        cx.defer_in(window, move |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                let after = editor.value();
                let (_, new) = changed_ranges(&before, &after);
                let (added, rest) = (&after[new.clone()], &after[new.end..]);
                let is_enter =
                    added.starts_with('\n') && added.trim_matches(['\n', ' ', '\t']).is_empty();
                let line = rest.split_inclusive('\n').next();
                if !is_enter || !line.is_some_and(|line| line.ends_with("\r\n")) {
                    return;
                }
                let cursor = editor.cursor();
                let to_cursor = after.get(new.start..cursor).unwrap_or_default();
                let cursor = cursor + to_cursor.matches('\n').count();
                editor.set_selected_range(new, cx);
                editor.replace(added.replace('\n', "\r\n"), window, cx);
                editor.set_selected_range(cursor..cursor, cx);
            });
        });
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

/// Where the first line in view starts, and its row. None at the top, where new lines may show.
fn first_line(editor: &EditorState, text: &str) -> Option<(usize, usize)> {
    let line = editor.visible_row_range()?.start;
    let start = text.split_inclusive('\n').take(line).map(str::len).sum();
    let row = editor.display_map().buffer_line_to_display_row(line);
    (line > 0).then_some((start, row))
}

fn moved_by(editor: &EditorState, first: Option<(usize, usize)>, text: &str) -> f64 {
    let (Some((start, old_row)), Some(height)) = (first, editor.line_height()) else {
        return 0.0;
    };
    let line = text[..start].matches('\n').count();
    let row = editor.display_map().buffer_line_to_display_row(line);
    (row as f64 - old_row as f64) * f64::from(f32::from(height))
}

pub(super) fn moved(offset: usize, old: &Range<usize>, new: &Range<usize>) -> usize {
    if offset >= old.end {
        offset - old.end + new.end
    } else {
        offset.min(new.end)
    }
}

/// Keeps a cursor inside changed text on its line, for example when a save cuts trailing spaces.
fn same_line_and_column(
    offset: usize,
    old_text: &str,
    old: &Range<usize>,
    new_text: &str,
    new: &Range<usize>,
) -> usize {
    if offset <= old.start {
        return offset;
    }
    if offset >= old.end {
        return moved(offset, old, new);
    }
    let before = &old_text[old.start..offset];
    let column = before.len() - before.rfind('\n').map_or(0, |newline| newline + 1);
    let mut lines = new_text[new.clone()].split_inclusive('\n');
    let skipped: usize = lines
        .by_ref()
        .take(before.matches('\n').count())
        .map(str::len)
        .sum();
    let line = lines.next().unwrap_or_default().trim_end_matches('\n');
    let column = (0..=column.min(line.len())).rfind(|column| line.is_char_boundary(*column));
    new.start + skipped + column.unwrap_or_default()
}

pub(super) fn changed_ranges(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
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
