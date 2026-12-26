use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, Context, Div, Entity, Window, prelude::*};
use gpui_component::Rope;
use gpui_component::input::{
    EditorState, MoveDown, MovePageDown, MovePageUp, MoveUp, Redo, RopeExt as _, Undo,
};
use sage_editor::{LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, LargeFileProfile};

use crate::state::ActiveOverlay;

use super::code_tab_follow::changed_ranges_rope;
use super::code_tab_keys::{
    CloseFindBar, FindInFile, FindNext, FindPrevious, GoToLine, GoToSymbol, ReplaceAllInFile,
    ReplaceInFile, SaveFile,
};
use super::diff_tab::{NextChange, PreviousChange};
use super::file_options::PickFileOption;

const MAX_UNDO_STEPS: usize = 100;
const MAX_UNDO_BYTES: usize = 512 * 1024;
const MAX_PARKED_TABS: usize = 64;
const MAX_COALESCE_TEXT_BYTES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveHistoryOp {
    Undo,
    Redo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryUpdate {
    Record,
    Live(LiveHistoryOp),
    None,
}

#[derive(Clone, Copy)]
pub(super) enum CodeTabCommand {
    Find(bool),
    StepFind(bool),
    ReplaceAll,
    Notch(ActiveOverlay),
    Save,
    Close,
    StepChange(bool),
    MoveCursor,
    History(LiveHistoryOp),
}

pub(super) trait CodeTabActions: Sized + 'static {
    fn on_cmd(&mut self, cmd: CodeTabCommand, w: &mut Window, cx: &mut Context<Self>);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UndoStep {
    pub(super) old_range: Range<usize>,
    pub(super) old_text: String,
    pub(super) new_range: Range<usize>,
    pub(super) new_text: String,
}

impl UndoStep {
    fn byte_len(&self) -> usize {
        self.old_text.len() + self.new_text.len()
    }
}

#[derive(Default)]
pub(super) struct TabUndoHistory {
    undos: VecDeque<UndoStep>,
    redos: VecDeque<UndoStep>,
    total_bytes: usize,
    tip_hash: Option<u64>,
    coalesce_open: bool,
}

impl TabUndoHistory {
    pub(super) fn is_empty(&self) -> bool {
        self.undos.is_empty() && self.redos.is_empty()
    }

    pub(super) fn validate_or_clear(&mut self, rope: &Rope) {
        let hash = hash_rope(rope);
        if self.tip_hash != Some(hash) {
            self.clear();
            self.tip_hash = Some(hash);
        }
    }

    pub(super) fn clear(&mut self) {
        self.undos.clear();
        self.redos.clear();
        self.total_bytes = 0;
        self.coalesce_open = false;
    }

    pub(super) fn record_edit(&mut self, old_rope: &Rope, new_rope: &Rope) {
        let (old_range, new_range) = changed_ranges_rope(old_rope, new_rope);
        if old_range.is_empty() && new_range.is_empty() {
            return;
        }
        let old_text = old_rope.slice(old_range.clone()).to_string();
        let new_text = new_rope.slice(new_range.clone()).to_string();
        let step_bytes = old_text.len() + new_text.len();
        self.clear_redos();
        if step_bytes > MAX_UNDO_BYTES {
            self.clear();
            self.tip_hash = Some(hash_rope(new_rope));
            return;
        }
        let can_coalesce = self.coalesce_open
            && old_range.is_empty()
            && !new_text.contains(['\n', '\r'])
            && self.undos.back().is_some_and(|prev| {
                prev.old_range.is_empty()
                    && !prev.new_text.contains(['\n', '\r'])
                    && prev.new_range.end == old_range.start
                    && prev.new_text.len() + new_text.len() <= MAX_COALESCE_TEXT_BYTES
            });
        if can_coalesce && let Some(prev) = self.undos.back_mut() {
            prev.new_text.push_str(&new_text);
            prev.new_range.end += new_text.len();
            self.total_bytes += new_text.len();
        } else {
            let step = UndoStep {
                old_range,
                old_text,
                new_range,
                new_text,
            };
            self.undos.push_back(step);
            self.total_bytes += step_bytes;
        }
        self.coalesce_open = true;
        self.enforce_bounds();
        self.tip_hash = Some(hash_rope(new_rope));
    }

    pub(super) fn on_live_replay(&mut self, op: LiveHistoryOp, old_rope: &Rope, new_rope: &Rope) {
        self.coalesce_open = false;
        let (old_range, new_range) = changed_ranges_rope(old_rope, new_rope);
        if old_range.is_empty() && new_range.is_empty() {
            return;
        }
        let removed = old_rope.slice(old_range.clone()).to_string();
        let inserted = new_rope.slice(new_range.clone()).to_string();
        if op == LiveHistoryOp::Undo {
            if let Some(prev) = self.undos.back_mut()
                && prev.old_range.is_empty()
                && inserted.is_empty()
                && prev.new_range.end == old_range.end
                && prev.new_text.ends_with(&removed)
                && removed.len() < prev.new_text.len()
            {
                prev.new_text.truncate(prev.new_text.len() - removed.len());
                prev.new_range.end -= removed.len();
                self.redos.push_back(UndoStep {
                    old_range: new_range.start..new_range.start,
                    old_text: String::new(),
                    new_range: old_range,
                    new_text: removed,
                });
            } else if self.undos.back().is_some_and(|s| {
                s.new_range == old_range && s.new_text == removed && s.old_text == inserted
            }) {
                let popped = self.undos.pop_back().expect("checked");
                self.redos.push_back(popped);
            } else {
                let step = UndoStep {
                    old_range: new_range,
                    old_text: inserted,
                    new_range: old_range,
                    new_text: removed,
                };
                self.total_bytes += step.byte_len();
                self.redos.push_back(step);
            }
        } else if self.redos.back().is_some_and(|s| {
            s.old_range == old_range && s.old_text == removed && s.new_text == inserted
        }) {
            let popped = self.redos.pop_back().expect("checked");
            self.undos.push_back(popped);
        } else {
            let step = UndoStep {
                old_range,
                old_text: removed,
                new_range,
                new_text: inserted,
            };
            self.total_bytes += step.byte_len();
            self.undos.push_back(step);
        }
        self.enforce_bounds();
        self.tip_hash = Some(hash_rope(new_rope));
    }

    pub(super) fn apply_step(
        &mut self,
        op: LiveHistoryOp,
        current: &Rope,
    ) -> Option<(Rope, usize)> {
        let is_undo = op == LiveHistoryOp::Undo;
        let step = if is_undo {
            self.undos.pop_back()?
        } else {
            self.redos.pop_back()?
        };
        let (match_range, match_text, replacement, cursor) = if is_undo {
            (
                &step.new_range,
                &step.new_text,
                &step.old_text,
                step.old_range.start + step.old_text.len(),
            )
        } else {
            (
                &step.old_range,
                &step.old_text,
                &step.new_text,
                step.new_range.end,
            )
        };
        if current.len() < match_range.end
            || !current
                .slice(match_range.clone())
                .bytes()
                .eq(match_text.bytes())
        {
            self.total_bytes = self.total_bytes.saturating_sub(step.byte_len());
            self.clear();
            self.tip_hash = Some(hash_rope(current));
            return None;
        }
        let next = Rope::from(format!(
            "{}{}{}",
            current.slice(0..match_range.start),
            replacement,
            current.slice(match_range.end..current.len())
        ));
        if is_undo {
            self.redos.push_back(step);
        } else {
            self.undos.push_back(step);
        }
        self.coalesce_open = false;
        self.tip_hash = Some(hash_rope(&next));
        Some((next, cursor))
    }

    fn clear_redos(&mut self) {
        let dropped: usize = self.redos.drain(..).map(|s| s.byte_len()).sum();
        self.total_bytes = self.total_bytes.saturating_sub(dropped);
    }

    fn enforce_bounds(&mut self) {
        for queue in [&mut self.undos, &mut self.redos] {
            while queue.len() > MAX_UNDO_STEPS {
                let len = queue.pop_front().map_or(0, |s| s.byte_len());
                self.total_bytes = self.total_bytes.saturating_sub(len);
            }
        }
        while self.total_bytes > MAX_UNDO_BYTES {
            let queue = if self.undos.len() >= self.redos.len() {
                &mut self.undos
            } else {
                &mut self.redos
            };
            let Some(evicted) = queue.pop_front() else {
                self.total_bytes = 0;
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.byte_len());
        }
    }
}

#[derive(Default)]
pub(super) struct ParkedUndoMap {
    entries: HashMap<String, (u64, TabUndoHistory)>,
    seq: u64,
}

impl ParkedUndoMap {
    pub(super) fn park(&mut self, tab_id: String, history: TabUndoHistory) {
        if history.is_empty() {
            self.entries.remove(&tab_id);
            return;
        }
        self.seq = self.seq.wrapping_add(1);
        self.entries.insert(tab_id, (self.seq, history));
        while self.entries.len() > MAX_PARKED_TABS {
            if let Some(k) = self
                .entries
                .iter()
                .min_by_key(|e| e.1.0)
                .map(|e| e.0.clone())
            {
                self.entries.remove(&k);
            }
        }
    }

    pub(super) fn take(&mut self, tab_id: &str) -> TabUndoHistory {
        self.entries
            .remove(tab_id)
            .map(|(_, h)| h)
            .unwrap_or_default()
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.entries.retain(|id, _| keep(id));
    }
}

pub(super) fn inspect_rope_after_edit(
    old_rope: &Rope,
    new_rope: &Rope,
    prev: LargeFileProfile,
) -> LargeFileProfile {
    let total_bytes = new_rope.len();
    if total_bytes <= LARGE_FILE_DISABLE_HIGHLIGHT_BYTES {
        return LargeFileProfile::inspect_chunks(new_rope.chunks(), total_bytes);
    }
    let (_, new_range) = changed_ranges_rope(old_rope, new_rope);
    let start_line = new_rope.offset_to_point(new_range.start).row;
    let end_line = new_rope.offset_to_point(new_range.end).row;
    let mut max_line = prev.max_line_bytes;
    for row in start_line..=end_line.min(new_rope.lines_len().saturating_sub(1)) {
        let len = new_rope.slice_line(row).len();
        if len > max_line {
            max_line = len;
        }
    }
    super::code_options::inspect_rope_large_file(new_rope, max_line)
}

pub(super) fn bind_code_tab_actions<V: CodeTabActions>(
    div: Div,
    can_replace: bool,
    cx: &mut Context<V>,
) -> Div {
    use CodeTabCommand as C;
    macro_rules! bind {
        ($el:expr, $m:ident $(, $t:ty => $c:expr)* $(,)?) => {{
            let mut el = $el;
            $(el = el.$m(cx.listener(|v, _: &$t, w, cx| v.on_cmd($c, w, cx)));)*
            el
        }};
    }
    let d = div
        .when(
            can_replace,
            |t| bind!(t, on_action, ReplaceAllInFile => C::ReplaceAll),
        )
        .on_action(cx.listener(|v, p: &PickFileOption, w, cx| {
            v.on_cmd(C::Notch(ActiveOverlay::FileOption(p.0)), w, cx)
        }));
    let d = bind!(d, on_action, FindInFile => C::Find(false), ReplaceInFile => C::Find(true),
        FindNext => C::StepFind(true), FindPrevious => C::StepFind(false),
        GoToLine => C::Notch(ActiveOverlay::GoToLine), GoToSymbol => C::Notch(ActiveOverlay::GoToSymbol),
        SaveFile => C::Save, CloseFindBar => C::Close,
        NextChange => C::StepChange(true), PreviousChange => C::StepChange(false));
    bind!(d, capture_action, MoveUp => C::MoveCursor, MoveDown => C::MoveCursor,
        MovePageUp => C::MoveCursor, MovePageDown => C::MoveCursor,
        Undo => C::History(LiveHistoryOp::Undo), Redo => C::History(LiveHistoryOp::Redo))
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

fn hash_rope(rope: &Rope) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    rope.len().hash(&mut hasher);
    for chunk in rope.chunks() {
        chunk.as_bytes().hash(&mut hasher);
    }
    hasher.finish()
}
