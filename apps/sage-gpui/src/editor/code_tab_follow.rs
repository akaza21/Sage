use std::ops::Range;

use gpui::{Action, App, Context, Focusable as _, SharedString, Window};
use gpui_component::Rope;
use gpui_component::input::{EditorState, RopeExt as _};

use super::code_tab::CodeTabView;
use super::file_options::format_line_ending_label;

impl CodeTabView {
    pub(super) fn has_old_text(&self, cx: &Context<Self>) -> bool {
        let document = self.document.read(cx);
        document.loading || document.loads != self.shown_load
    }

    pub(super) fn show_loaded_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (loads, revision, large_file) = {
            let document = self.document.read(cx);
            (
                document.loads,
                document.content_revision,
                document.large_file,
            )
        };
        if loads == self.shown_load {
            return;
        }
        let read_again = std::mem::replace(&mut self.shown_load, loads) > 0;
        self.synced_doc_revision = revision;
        self.large_file = large_file;
        let (doc_rope, display_text) = self.document.update(cx, |document, _| {
            let shared = document
                .display_override
                .clone()
                .or_else(|| document.loaded_shared.take())
                .unwrap_or_else(|| SharedString::from(document.text.to_string()));
            (document.text.0.clone(), shared)
        });
        self.match_decorations.set(Vec::new(), cx);
        self.cursor_marks.set(Vec::new(), cx);
        if large_file.plain_text {
            self.language = "text";
            self.options.folding = false;
        } else {
            self.language = self.document.read(cx).language();
        }
        let language = self.language;
        let folding = self.options.folding;
        self.editor.update(cx, |editor, cx| {
            editor.set_folding(folding, window, cx);
            editor.set_highlighter(language, cx);
            editor.set_readonly(large_file.chunked_single_line, cx);
            if read_again && !large_file.chunked_single_line {
                keep_place_rope(editor, &doc_rope, cx, |editor, _, cx| {
                    editor.set_value(display_text, window, cx);
                });
            } else {
                editor.set_value(display_text, window, cx);
            }
        });
        self.changes_revision = self.changes_revision.wrapping_add(1);
        self.apply_gutter_decorations(cx);
        self.restore_place(cx);
        self.sync_cursor_position(self.editor.clone(), cx);
        self.mark_around_cursor_soon(cx);
        self.find.update(cx, |find, cx| find.text_changed(cx));
    }

    pub(super) fn follow_document(
        &mut self,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_old_text(cx) || self.synced_doc_revision == revision {
            return;
        }
        self.synced_doc_revision = revision;
        let (target, large_file, display_override) = {
            let document = self.document.read(cx);
            (
                document.text.0.clone(),
                document.large_file,
                document.display_override.clone(),
            )
        };
        let became_plain = large_file.plain_text && !self.large_file.plain_text;
        self.large_file = large_file;
        if became_plain {
            self.language = "text";
            self.options.folding = false;
        }
        self.following_document = true;
        self.editor.update(cx, |editor, cx| {
            if became_plain {
                editor.set_folding(false, window, cx);
                editor.set_highlighter("text", cx);
            }
            editor.set_readonly(large_file.chunked_single_line, cx);
            if large_file.chunked_single_line {
                if let Some(chunked) = display_override {
                    editor.set_value(chunked, window, cx);
                }
                return;
            }
            if editor.text().len() == target.len() && *editor.text() == target {
                return;
            }
            keep_place_rope(editor, &target, cx, |editor, (old, new), cx| {
                editor.set_selected_range(old, cx);
                let inserted = target.slice(new).to_string();
                editor.replace(inserted, window, cx);
                if editor.text().len() != target.len() || *editor.text() != target {
                    editor.set_value(target.to_string(), window, cx);
                }
            });
        });
        self.following_document = false;
    }

    pub(super) fn enforce_large_file_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc_lf = self.document.read(cx).large_file;
        let left_plain = self.large_file.plain_text && !doc_lf.plain_text;
        self.large_file = doc_lf;
        if left_plain {
            self.applied_revisions.0 = u64::MAX;
            return;
        }
        if self.large_file.plain_text && (self.language != "text" || self.options.folding) {
            self.language = "text";
            self.options.folding = false;
            self.editor.update(cx, |editor, cx| {
                editor.set_folding(false, window, cx);
                editor.set_highlighter("text", cx);
            });
            self.changes_revision = self.changes_revision.wrapping_add(1);
            self.apply_gutter_decorations(cx);
            self.mark_around_cursor_soon(cx);
        }
    }

    pub(super) const fn language(&self) -> &'static str {
        self.language
    }

    pub(super) fn line_ending_label(&self, cx: &App) -> &'static str {
        format_line_ending_label(&self.document.read(cx).doc_line_ending)
    }

    pub(super) fn cursor_line_col(&self) -> (usize, usize) {
        self.last_cursor
    }

    pub(super) fn focus_editor(&mut self, cx: &mut Context<Self>) {
        self.focus_editor_pending = true;
        cx.notify();
    }

    pub(super) fn is_read_only(&self, cx: &App) -> bool {
        self.document.read(cx).is_edit_locked() || self.large_file.chunked_single_line
    }

    pub(super) fn run_in_last_edited_view<A: Action>(
        &mut self,
        action: &A,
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

fn keep_place_rope(
    editor: &mut EditorState,
    text: &Rope,
    cx: &mut Context<EditorState>,
    change: impl FnOnce(&mut EditorState, (Range<usize>, Range<usize>), &mut Context<EditorState>),
) {
    let shown = editor.text().clone();
    let (old, new) = changed_ranges_rope(&shown, text);
    let (selected, reversed) = (editor.selected_range(), editor.is_selection_reversed());
    let (scroll_top, first) = (editor.scroll_y_f64(), first_line(editor, &shown));
    change(editor, (old.clone(), new.clone()), cx);
    let place = |offset| same_line_and_column(offset, &shown, &old, text, &new);
    let selected = place(selected.start)..place(selected.end);
    editor.set_selected_range_with_direction(selected, reversed, cx);
    let first = first.map(|(start, row)| (place(start), row));
    editor.set_scroll_y_f64(scroll_top - moved_by(editor, first, text), cx);
}

/// Where the first line in view starts, and its row. None at the top, where new lines may show.
fn first_line(editor: &EditorState, text: &Rope) -> Option<(usize, usize)> {
    let line = editor.visible_row_range()?.start;
    let start = text.line_start_offset(line);
    let row = editor.display_map().buffer_line_to_display_row(line);
    (line > 0).then_some((start, row))
}

fn moved_by(editor: &EditorState, first: Option<(usize, usize)>, text: &Rope) -> f64 {
    let (Some((start, old_row)), Some(height)) = (first, editor.line_height()) else {
        return 0.0;
    };
    let line = text.offset_to_point(start).row;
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
    old_text: &Rope,
    old: &Range<usize>,
    new_text: &Rope,
    new: &Range<usize>,
) -> usize {
    if offset <= old.start {
        return offset;
    }
    if offset >= old.end {
        return moved(offset, old, new);
    }
    let mut newlines = 0usize;
    let mut column = 0usize;
    for byte in old_text.slice(old.start..offset).bytes() {
        if byte == b'\n' {
            newlines += 1;
            column = 0;
        } else {
            column += 1;
        }
    }
    let new_slice = new_text.slice(new.clone());
    let mut skipped = 0usize;
    let mut seen_newlines = 0usize;
    let mut line_len = 0usize;
    let mut prev_cr = false;
    for byte in new_slice.bytes() {
        if seen_newlines < newlines {
            skipped += 1;
            if byte == b'\n' {
                seen_newlines += 1;
            }
        } else if byte == b'\n' {
            if prev_cr {
                line_len = line_len.saturating_sub(1);
            }
            break;
        } else {
            prev_cr = byte == b'\r';
            line_len += 1;
        }
    }
    let target = (new.start + skipped + column.min(line_len)).min(new.end);
    new_text.floor_char_boundary(target)
}

fn common_suffix_len_chunks<'a>(
    mut old_chunks: impl Iterator<Item = &'a str>,
    mut new_chunks: impl Iterator<Item = &'a str>,
    max_end: usize,
) -> usize {
    let mut same = 0usize;
    let mut ob = old_chunks.next().unwrap_or("").as_bytes();
    let mut nb = new_chunks.next().unwrap_or("").as_bytes();
    while same < max_end && !ob.is_empty() && !nb.is_empty() {
        let step = ob.len().min(nb.len()).min(max_end - same);
        let o_tail = &ob[ob.len() - step..];
        let n_tail = &nb[nb.len() - step..];
        if o_tail == n_tail {
            same += step;
            ob = &ob[..ob.len() - step];
            nb = &nb[..nb.len() - step];
            if ob.is_empty() {
                ob = old_chunks.next().unwrap_or("").as_bytes();
            }
            if nb.is_empty() {
                nb = new_chunks.next().unwrap_or("").as_bytes();
            }
        } else {
            let diff = o_tail
                .iter()
                .rev()
                .zip(n_tail.iter().rev())
                .position(|(a, b)| a != b)
                .unwrap_or(step);
            same += diff;
            break;
        }
    }
    same
}

pub(super) fn changed_ranges_rope(old: &Rope, new: &Rope) -> (Range<usize>, Range<usize>) {
    let mut start = 0usize;
    let mut old_chunks = old.chunks();
    let mut new_chunks = new.chunks();
    let (mut oc, mut nc) = (
        old_chunks.next().unwrap_or(""),
        new_chunks.next().unwrap_or(""),
    );
    let (mut oi, mut ni) = (0usize, 0usize);
    while !oc.is_empty() && !nc.is_empty() {
        let ob = &oc.as_bytes()[oi..];
        let nb = &nc.as_bytes()[ni..];
        let step = ob.len().min(nb.len());
        if ob[..step] == nb[..step] {
            start += step;
            oi += step;
            ni += step;
            if oi == oc.len() {
                oc = old_chunks.next().unwrap_or("");
                oi = 0;
            }
            if ni == nc.len() {
                nc = new_chunks.next().unwrap_or("");
                ni = 0;
            }
        } else {
            let diff = ob
                .iter()
                .zip(nb.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(step);
            start += diff;
            break;
        }
    }
    let start = old
        .floor_char_boundary(start)
        .min(new.floor_char_boundary(start));
    let max_end = (old.len() - start).min(new.len() - start);
    let same_end = common_suffix_len_chunks(
        old.chunks_at(old.len()).0.reversed(),
        new.chunks_at(new.len()).0.reversed(),
        max_end,
    );
    let old_end = old.ceil_char_boundary(old.len() - same_end);
    let new_end = new.ceil_char_boundary(new.len() - same_end);
    let same_end = (old.len() - old_end).min(new.len() - new_end);
    (start..old.len() - same_end, start..new.len() - same_end)
}

pub(super) fn changed_ranges_str_rope(old: &str, new: &Rope) -> (Range<usize>, Range<usize>) {
    let old_bytes = old.as_bytes();
    let mut start = 0usize;
    for chunk in new.chunks() {
        let rest = &old_bytes[start..];
        let step = rest.len().min(chunk.len());
        if rest[..step] == chunk.as_bytes()[..step] {
            start += step;
            if start == old_bytes.len() {
                break;
            }
        } else {
            let diff = rest[..step]
                .iter()
                .zip(chunk.as_bytes()[..step].iter())
                .position(|(a, b)| a != b)
                .unwrap_or(step);
            start += diff;
            break;
        }
    }
    while start > 0 && !old.is_char_boundary(start) {
        start -= 1;
    }
    let start = start.min(new.floor_char_boundary(start));
    let max_end = (old.len() - start).min(new.len() - start);
    let same_end = common_suffix_len_chunks(
        std::iter::once(&old[start..]),
        new.chunks_at(new.len()).0.reversed(),
        max_end,
    );
    let mut old_end = old.len() - same_end;
    while old_end < old.len() && !old.is_char_boundary(old_end) {
        old_end += 1;
    }
    let new_end = new.ceil_char_boundary(new.len() - same_end);
    let same_end = (old.len() - old_end).min(new.len() - new_end);
    (start..old.len() - same_end, start..new.len() - same_end)
}
