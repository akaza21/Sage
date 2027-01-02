//! What the saved editor options mean for the code on screen.

use std::cell::{Cell, RefCell};
use std::hash::Hasher;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui::{App, Context, Entity, Hsla, Pixels, SharedString, Window, px};
use gpui_component::ActiveTheme as _;
use gpui_component::Rope;
use gpui_component::input::{EditorState, RopeExt as _, TabSize};
use sage_domain::editor::{EditorDocument, FileDiff};
pub(super) use sage_editor::{
    CHUNKED_DISPLAY_LINE_BYTES, DiskFileStat, LARGE_FILE_DISABLE_HIGHLIGHT_BYTES,
    LARGE_FILE_MAX_LINE_BYTES, LargeFileProfile, MAX_SAFE_SINGLE_LINE_BYTES,
    chunk_long_lines_for_display,
};
use sage_workbench_store::{EditorSettings, EditorValue};

const CHOSEN_FONTS: [(&str, &str); 4] = [
    ("cascadiaCode", "Cascadia Code"),
    ("consolas", "Consolas"),
    ("jetbrainsMono", "JetBrains Mono"),
    ("firaCode", "Fira Code"),
];

#[derive(Clone)]
pub(super) struct CodeOptions {
    pub(super) font_family: SharedString,
    pub(super) font_size: f32,
    pub(super) line_height: Pixels,
    pub(super) tab_size: usize,
    pub(super) insert_spaces: bool,
    pub(super) change_bars: bool,
    pub(super) word_wrap: bool,
    pub(super) line_numbers: bool,
    pub(super) relative_numbers: bool,
    indent_guides: bool,
    whitespace: bool,
    auto_close: bool,
    pub(super) folding: bool,
}

impl CodeOptions {
    pub(super) fn read(settings: &EditorSettings, cx: &App) -> Self {
        let is_on = |key| settings.get(key) == Some(&EditorValue::Bool(true));
        let number = |key, default| match settings.get(key) {
            Some(EditorValue::Int(value)) => *value,
            _ => default,
        };
        let text = |key| match settings.get(key) {
            Some(EditorValue::Text(value)) => *value,
            _ => "",
        };
        let font_size = (number("editor.fontSize", 13) as f32
            * sage_gpui_core::theme::active_ui_zoom_factor())
        .round()
        .clamp(9.0, 32.0);
        let line_height: f32 = text("editor.lineHeight").parse().unwrap_or(1.5);
        Self {
            font_family: installed_font(text("editor.fontFamily"), cx)
                .map_or_else(|| cx.theme().mono_font_family.clone(), Into::into),
            font_size,
            line_height: px((font_size * line_height).round()),
            tab_size: number("editor.tabSize", 2) as usize,
            insert_spaces: is_on("editor.insertSpaces"),
            change_bars: is_on("editor.gitGutter"),
            word_wrap: is_on("editor.wordWrap"),
            line_numbers: text("editor.lineNumbers") != "off",
            relative_numbers: text("editor.lineNumbers") == "relative",
            indent_guides: is_on("editor.indentGuides"),
            whitespace: is_on("editor.renderWhitespace"),
            auto_close: is_on("editor.autoClosingBrackets"),
            folding: is_on("editor.folding"),
        }
    }

    pub(super) fn apply(
        &self,
        editor: &mut EditorState,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        editor.set_line_number(self.line_numbers, window, cx);
        editor.set_soft_wrap(self.word_wrap, window, cx);
        editor.set_indent_guides(self.indent_guides, window, cx);
        editor.set_show_whitespaces(self.whitespace, window, cx);
        editor.set_auto_close(self.auto_close, window, cx);
        editor.set_folding(self.folding, window, cx);
        editor.set_tab_size(
            TabSize {
                tab_size: self.tab_size,
                hard_tabs: !self.insert_spaces,
            },
            cx,
        );
    }
}

pub(super) fn shows_side_by_side(settings: &EditorSettings) -> bool {
    settings.get("diffEditor.renderSideBySide") == Some(&EditorValue::Bool(true))
}

fn installed_font(choice: &str, cx: &App) -> Option<&'static str> {
    static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();
    let (_, family) = CHOSEN_FONTS.iter().find(|(key, _)| *key == choice)?;
    INSTALLED
        .get_or_init(|| cx.text_system().all_font_names())
        .iter()
        .any(|installed| installed == family)
        .then_some(family)
}

pub(super) fn rope_eq(a: &Rope, b: &Rope) -> bool {
    a.len() == b.len() && *a == *b
}

pub(super) fn rope_eq_str(rope: &Rope, other: &str) -> bool {
    if rope.len() != other.len() {
        return false;
    }
    let mut offset = 0usize;
    for chunk in rope.chunks() {
        let end = offset + chunk.len();
        if other.as_bytes().get(offset..end) != Some(chunk.as_bytes()) {
            return false;
        }
        offset = end;
    }
    offset == other.len()
}

pub(super) fn inspect_rope_after_edit(
    new_rope: &Rope,
    new_range: Option<&Range<usize>>,
    prev: LargeFileProfile,
) -> LargeFileProfile {
    let total_bytes = new_rope.len();
    if total_bytes <= LARGE_FILE_DISABLE_HIGHLIGHT_BYTES {
        return LargeFileProfile::inspect_chunks(new_rope.chunks(), total_bytes);
    }
    let mut max_line = prev.max_line_bytes;
    if let Some(new_range) = new_range {
        let start_line = new_rope.offset_to_point(new_range.start).row;
        let end_line = new_rope.offset_to_point(new_range.end).row;
        for row in start_line..=end_line.min(new_rope.lines_len().saturating_sub(1)) {
            max_line = max_line.max(new_rope.slice_line(row).len());
        }
    }
    inspect_rope_large_file(new_rope, max_line)
}

pub(super) fn hash_rope(rope: &Rope) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write_usize(rope.len());
    for chunk in rope.chunks() {
        hasher.write(chunk.as_bytes());
    }
    hasher.finish()
}

fn inspect_rope_large_file(rope: &Rope, hint_max_line: usize) -> LargeFileProfile {
    let total_bytes = rope.len();
    let lines = rope.lines_len();
    let mut max_line = hint_max_line;
    let sample_count = if lines <= 2_048 && total_bytes > LARGE_FILE_MAX_LINE_BYTES {
        lines
    } else {
        lines.min(64)
    };
    for idx in 0..sample_count {
        let len = rope.slice_line(idx).len();
        if len > max_line {
            max_line = len;
        }
    }
    LargeFileProfile::from_metrics(total_bytes, max_line)
}

#[derive(Clone)]
pub(super) struct LockedText {
    pub(super) text: SharedString,
    line_starts: Arc<[usize]>,
}

impl LockedText {
    pub(super) fn line_starting_at(&self, row: usize) -> Option<usize> {
        self.line_starts
            .binary_search(&row)
            .ok()
            .map(|line| line + 1)
    }

    pub(super) fn row_of_line(&self, line: usize) -> usize {
        let last = self.line_starts.len().saturating_sub(1);
        let line = line.saturating_sub(1).min(last);
        self.line_starts.get(line).copied().unwrap_or_default()
    }

    pub(super) fn line_and_column(&self, rows: &Rope, row: usize, column: usize) -> (usize, usize) {
        let line = self.line_starts.partition_point(|start| *start <= row);
        let first = self.row_of_line(line);
        let before: usize = (first..row)
            .map(|row| rows.slice_line(row).chars().count())
            .sum();
        (line, before + column + 1)
    }

    pub(super) fn original_text(&self, rows: &Rope, range: Range<usize>) -> String {
        let first = rows.offset_to_point(range.start).row;
        let shown = rows.slice(range).to_string();
        let mut original = String::with_capacity(shown.len());
        for (row, text) in (first..).zip(shown.split('\n')) {
            if row > first && self.line_starting_at(row).is_some() {
                original.push('\n');
            }
            original.push_str(text);
        }
        original
    }
}

pub(super) fn inspect_and_chunk_display(content: &str) -> (LargeFileProfile, Option<LockedText>) {
    let profile = LargeFileProfile::inspect_str(content);
    let display = profile.chunked_single_line.then(|| {
        let chunked = chunk_long_lines_for_display(content, CHUNKED_DISPLAY_LINE_BYTES);
        LockedText {
            text: chunked.text.into(),
            line_starts: chunked.line_starts.into(),
        }
    });
    (profile, display)
}

#[derive(Default)]
pub(super) struct MarksLaneCache {
    pub(super) cached: RefCell<Option<(MarksCacheKey, Vec<BinnedMark>)>>,
}

#[derive(PartialEq)]
pub(super) struct MarksCacheKey {
    pub(super) doc_revision: u64,
    pub(super) changes_revision: u64,
    pub(super) find_ptr: usize,
    pub(super) find_len: usize,
    pub(super) find_first: Option<usize>,
    pub(super) find_last: Option<usize>,
    pub(super) show_changes: bool,
    pub(super) folded_len: usize,
    pub(super) content_height_bits: u32,
    pub(super) lane_height_bits: u32,
    pub(super) warning_color: Hsla,
}

#[derive(Clone, Copy)]
pub(super) struct BinnedMark {
    pub(super) top_offset_px: f32,
    pub(super) height_px: f32,
    pub(super) color: Hsla,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveHistoryOp {
    Undo,
    Redo,
}

pub(super) fn drop_editor_syntax_tree(
    editor: &Entity<EditorState>,
    lang: &'static str,
    cx: &mut App,
) {
    editor.update(cx, |ed, cx| {
        if ed.display_map().folded_ranges().is_empty() {
            ed.set_highlighter(lang, cx);
        }
    });
}

pub(super) fn schedule_history_fallback<V: 'static>(
    editor: &Entity<EditorState>,
    pending_op: Rc<Cell<Option<LiveHistoryOp>>>,
    op: LiveHistoryOp,
    window: &mut Window,
    cx: &mut Context<V>,
    apply: impl FnOnce(&mut V, LiveHistoryOp, &mut Window, &mut Context<V>) + 'static,
) {
    let before = editor.read(cx).text().clone();
    pending_op.set(Some(op));
    let editor = editor.clone();
    cx.defer_in(window, move |this, window, cx| {
        let cur = editor.read(cx).text();
        if cur.len() != before.len() || *cur != before {
            return;
        }
        pending_op.set(None);
        apply(this, op, window, cx);
    });
}

pub(super) fn apply_parked_to_editor(
    editor: &Entity<EditorState>,
    next_rope: &Rope,
    cursor: usize,
    scroll: f64,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |ed, cx| {
        ed.set_value(next_rope.to_string(), window, cx);
        let pos = cursor.min(ed.text().len());
        ed.set_selected_range(pos..pos, cx);
        ed.set_scroll_y_f64(scroll, cx);
    });
}

pub(super) struct DiskSyncOutcome {
    pub(super) fast_unchanged: bool,
    pub(super) unchanged_base: Option<sage_domain::editor::DocumentVersion>,
    pub(super) stat: Option<DiskFileStat>,
    pub(super) document: Option<EditorDocument>,
    pub(super) large_file: Option<LargeFileProfile>,
    pub(super) display_override: Option<LockedText>,
    pub(super) is_deleted: bool,
    pub(super) unreadable: Option<String>,
    pub(super) was_not_read: bool,
    pub(super) diff: Option<Option<FileDiff>>,
}
