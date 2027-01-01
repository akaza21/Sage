use std::ops::Range;
use std::time::Duration;

use gpui::{App, ClipboardItem, Context, Entity, Focusable as _, Task, Window};
use gpui_component::Rope;
use gpui_component::input::{
    EditorState, Position, RangeDecoration, RangeDecorationStyle, RopeExt as _,
};
use sage_editor::MAX_SAFE_SINGLE_LINE_BYTES;
use sage_workbench_store::EditorPlace;

use sage_gpui_core::state::{EditorSideAt, WorkbenchState};

use super::code_document::CodeDocument;
use super::code_tab::{CodeTabEvent, CodeTabView};
use super::rail_search_model::{SearchJumpTarget, resolve_jump_in_document};
use super::symbols::lsp_bridge::definitions::utf16_position_to_char_position;
use super::symbols::symbol_at;

const RECORD_DELAY: Duration = Duration::from_millis(300);

pub(super) struct PlaceMemory {
    to_restore: Option<EditorPlace>,
    recording: Option<Task<()>>,
    caret: Option<PlacedCaret>,
}

#[derive(PartialEq)]
struct PlacedCaret {
    offset: usize,
    text_len: usize,
    load: u64,
    revision: u64,
}

impl PlaceMemory {
    pub(super) fn of_tab(side: EditorSideAt, tab_id: &str, state: &WorkbenchState) -> Self {
        Self {
            to_restore: state.editor_place(side, tab_id),
            recording: None,
            caret: None,
        }
    }
}

impl CodeTabView {
    pub(super) fn restore_place(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.place.to_restore.take() else {
            return;
        };
        if self.pending_jump.is_some() || place == EditorPlace::default() {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(place.cursor..place.cursor, cx);
            editor.set_scroll_y_f64(place.scroll_top, cx);
        });
    }

    pub(super) fn record_place_soon(&mut self, cx: &mut Context<Self>) {
        if self.has_old_text(cx)
            || self.place.to_restore.is_some()
            || self.place.recording.is_some()
        {
            return;
        }
        self.place.recording = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECORD_DELAY).await;
            let _ = this.update(cx, |view, cx| {
                view.place.recording = None;
                let editor = view.editor.read(cx);
                let place = EditorPlace {
                    cursor: editor.selected_range().end,
                    scroll_top: editor.scroll_y_f64(),
                };
                let tab_id = view.document.read(cx).tab_id.clone();
                view.state.update(cx, |st, cx| {
                    st.record_editor_place(view.side, &tab_id, place, cx);
                });
            });
        }));
    }

    pub(super) fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_match(
            SearchJumpTarget {
                line,
                ..Default::default()
            },
            window,
            cx,
        );
    }

    pub(super) fn run_pending_jump(
        &mut self,
        ready: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ready && let Some(target) = self.pending_jump.take() {
            if self.editor.read(cx).line_height().is_some() {
                self.apply_jump_to_match(target, window, cx);
            } else {
                cx.defer_in(window, move |view, window, cx| {
                    view.apply_jump_to_match(target, window, cx);
                });
            }
        }
    }

    pub(super) fn go_to_match(
        &mut self,
        target: SearchJumpTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_old_text(cx) || self.editor.read(cx).line_height().is_none() {
            self.pending_jump = Some(target);
            cx.notify();
            return;
        }
        self.apply_jump_to_match(target, window, cx);
    }

    pub(super) fn apply_jump_to_match(
        &mut self,
        mut target: SearchJumpTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(locked) = &self.document.read(cx).display_override {
            target.line = locked.row_of_line(target.line) + 1;
            target.utf16_column = 0;
        }
        let text = self.editor.read(cx).text();
        let (line_idx, mut col, highlight_range) = resolve_jump_in_rope(text, &target);
        if target.found.is_none() {
            let wanted = Position::new(line_idx as u32, target.utf16_column);
            if wanted.character > 0 && line_idx < text.lines_len() {
                col = utf16_position_to_char_position(text, &wanted).character as usize;
            }
        }
        let pos = Position::new(line_idx as u32, col as u32);
        let keyboard = window.focused(cx).filter(|_| target.leaves_keyboard);
        self.editor.update(cx, |ed, cx| {
            show_line_in_the_middle(ed, line_idx, cx);
            ed.set_cursor_position(pos, window, cx);
        });
        if let Some(keyboard) = keyboard {
            window.focus(&keyboard, cx);
        }
        if !self.find.read(cx).is_open() {
            let palette = self.state.read(cx).palette();
            let decs = highlight_range
                .filter(|range| range.len() <= MAX_SAFE_SINGLE_LINE_BYTES)
                .map(|range| {
                    vec![
                        RangeDecoration::new(range.clone())
                            .with_style(RangeDecorationStyle::Fill)
                            .with_color(palette.accent_surface),
                        RangeDecoration::new(range)
                            .with_style(RangeDecorationStyle::Frame)
                            .with_color(palette.accent),
                    ]
                })
                .unwrap_or_default();
            self.match_decorations.set(decs, cx);
        }
        let next = self.line_and_column(line_idx, col, cx);
        self.last_cursor = next;
        self.mark_around_cursor_soon(cx);
        self.show_symbol(cx);
        cx.emit(CodeTabEvent::CursorChanged);
        cx.notify();
    }

    fn line_and_column(&self, row: usize, column: usize, cx: &App) -> (usize, usize) {
        match &self.document.read(cx).display_override {
            Some(locked) => locked.line_and_column(self.editor.read(cx).text(), row, column),
            None => (row + 1, column + 1),
        }
    }

    pub(super) fn copy_unbroken(&self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let range = editor.selected_range();
        if let Some(locked) = &self.document.read(cx).display_override
            && !range.is_empty()
        {
            let text = locked.original_text(editor.text(), range);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.stop_propagation();
        }
    }

    pub(super) fn edit_long_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.last_cursor.0;
        self.in_document(cx, CodeDocument::edit_long_lines);
        self.go_to_line(line, window, cx);
    }

    pub(super) fn show_symbol(&self, cx: &mut Context<Self>) {
        let symbols = self.document.read(cx).symbols.as_deref();
        let place = match symbols.unwrap_or_default() {
            [] => None,
            symbols => Some(symbol_at(symbols, self.last_cursor.0).cloned()),
        };
        self.path_bar
            .update(cx, |bar, cx| bar.show_symbol(place, cx));
    }

    pub(super) fn show_cursor_before<A>(
        &mut self,
        _: &A,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            let line = editor.cursor_position().line as usize;
            if editor.focus_handle(cx).is_focused(window) {
                show_line_in_the_middle(editor, line, cx);
            }
        });
    }

    pub(super) fn sync_cursor_position(
        &mut self,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.record_place_soon(cx);
        let shown = editor.read(cx);
        let caret = Some(PlacedCaret {
            offset: shown.cursor(),
            text_len: shown.text().len(),
            load: self.shown_load,
            revision: self.synced_doc_revision,
        });
        if self.place.caret == caret {
            return;
        }
        let pos = shown.cursor_position();
        self.place.caret = caret;
        self.mark_around_cursor_soon(cx);
        let next = self.line_and_column(pos.line as usize, pos.character as usize, cx);
        if next == self.last_cursor {
            return;
        }
        self.last_cursor = next;
        self.show_symbol(cx);
        cx.emit(CodeTabEvent::CursorChanged);
    }
}

fn resolve_jump_in_rope(
    rope: &Rope,
    target: &SearchJumpTarget,
) -> (usize, usize, Option<Range<usize>>) {
    const WINDOW_HALF_LINES: usize = 50;
    const MAX_WINDOW_BYTES: usize = 1024 * 1024;
    let total_lines = rope.lines_len();
    let wanted = target.line.saturating_sub(1);
    if total_lines == 0 {
        return (wanted, 0, None);
    }
    let anchor = wanted.min(total_lines.saturating_sub(1));
    let start_line = anchor.saturating_sub(WINDOW_HALF_LINES);
    let end_line = (anchor + WINDOW_HALF_LINES + 1).min(total_lines);
    let base_offset = rope.line_start_offset(start_line);
    let slice = rope.slice_lines(start_line..end_line);
    if slice.len() > MAX_WINDOW_BYTES {
        let line_len = rope.line_len(anchor);
        let range = (wanted < total_lines && line_len > 0).then(|| {
            let line_start = rope.line_start_offset(wanted);
            line_start..line_start + line_len
        });
        return (wanted, 0, range);
    }
    let window_text = slice.to_string();
    let shifted = SearchJumpTarget {
        line: target.line.saturating_sub(start_line),
        found: target.found.clone(),
        ..Default::default()
    };
    let (local_line, col, local_range) = resolve_jump_in_document(&window_text, &shifted);
    (
        start_line + local_line,
        col,
        local_range.map(|r| (base_offset + r.start)..(base_offset + r.end)),
    )
}

fn show_line_in_the_middle(editor: &mut EditorState, line: usize, cx: &mut Context<EditorState>) {
    let (Some(shown), Some(height)) = (editor.visible_row_range(), editor.line_height()) else {
        return;
    };
    if shown.contains(&line) {
        return;
    }
    let row = editor.display_map().buffer_line_to_display_row(line) as f32;
    let middle = editor.input_bounds().size.height / 2.0 - height * row;
    let away = f64::from(f32::from(middle)) - editor.scroll_y_f64();
    editor.scroll_by_y_f64(away, cx);
}
