use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use gpui::{Context, Div, Window, prelude::*};
use gpui_component::Rope;
use gpui_component::input::{
    Copy, Cut, MoveDown, MovePageDown, MovePageUp, MoveUp, Redo, RopeExt as _, Undo,
};

use sage_gpui_core::state::ActiveOverlay;

use super::code_options::{LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, hash_rope, rope_eq};
pub(super) use super::code_options::{
    LiveHistoryOp, apply_parked_to_editor, schedule_history_fallback,
};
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
    Copy,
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

    pub(super) fn stamp_tip(&mut self, rope: &Rope) {
        if !self.is_empty() && self.tip_hash.is_none() {
            self.tip_hash = Some(hash_rope(rope));
        }
    }

    pub(super) fn break_coalescing(&mut self) {
        self.coalesce_open = false;
    }

    fn set_tip_hash(&mut self, rope: &Rope) {
        self.tip_hash = (rope.len() <= LARGE_FILE_DISABLE_HIGHLIGHT_BYTES).then(|| hash_rope(rope));
    }

    pub(super) fn clear(&mut self) {
        self.undos.clear();
        self.redos.clear();
        self.total_bytes = 0;
        self.coalesce_open = false;
    }

    pub(super) fn apply_update(
        &mut self,
        history: HistoryUpdate,
        old_rope: &Rope,
        new_rope: &Rope,
        ranges: (Range<usize>, Range<usize>),
    ) {
        match history {
            HistoryUpdate::Record => self.record_edit(old_rope, new_rope, ranges),
            HistoryUpdate::Live(op) => self.on_live_replay(op, old_rope, new_rope, ranges),
            HistoryUpdate::None => {}
        }
    }

    pub(super) fn record_edit(
        &mut self,
        old_rope: &Rope,
        new_rope: &Rope,
        (old_range, new_range): (Range<usize>, Range<usize>),
    ) {
        if old_range.is_empty() && new_range.is_empty() {
            return;
        }
        let old_text = old_rope.slice(old_range.clone()).to_string();
        let new_text = new_rope.slice(new_range.clone()).to_string();
        let step_bytes = old_text.len() + new_text.len();
        self.clear_redos();
        if step_bytes > MAX_UNDO_BYTES {
            self.clear();
            self.set_tip_hash(new_rope);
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
        self.set_tip_hash(new_rope);
    }

    pub(super) fn on_live_replay(
        &mut self,
        op: LiveHistoryOp,
        old_rope: &Rope,
        new_rope: &Rope,
        (old_range, new_range): (Range<usize>, Range<usize>),
    ) {
        self.coalesce_open = false;
        if old_range.is_empty() && new_range.is_empty() {
            return;
        }
        let removed = old_rope.slice(old_range.clone()).to_string();
        let inserted = new_rope.slice(new_range.clone()).to_string();
        let is_undo = op == LiveHistoryOp::Undo;
        if is_undo
            && let Some(prev) = self.undos.back_mut()
            && prev.old_range.is_empty()
            && inserted.is_empty()
            && prev.new_range.end == old_range.end
            && prev.new_text.ends_with(&removed)
            && removed.len() < prev.new_text.len()
        {
            prev.new_text.truncate(prev.new_text.len() - removed.len());
            prev.new_range.end -= removed.len();
            self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            let redo = UndoStep {
                old_range: new_range.start..new_range.start,
                old_text: String::new(),
                new_range: old_range,
                new_text: removed,
            };
            self.total_bytes += redo.byte_len();
            self.redos.push_back(redo);
        } else {
            let (src, dst) = if is_undo {
                (&mut self.undos, &mut self.redos)
            } else {
                (&mut self.redos, &mut self.undos)
            };
            if src.back().is_some_and(|s| {
                if is_undo {
                    s.new_range == old_range && s.new_text == removed && s.old_text == inserted
                } else {
                    s.old_range == old_range && s.old_text == removed && s.new_text == inserted
                }
            }) {
                dst.push_back(src.pop_back().expect("checked"));
            } else if consume_matching_steps(
                src,
                is_undo,
                old_rope,
                new_rope,
                &mut self.total_bytes,
            ) {
                let (old_range, old_text, new_range, new_text) = if is_undo {
                    (new_range, inserted, old_range, removed)
                } else {
                    (old_range, removed, new_range, inserted)
                };
                let net = UndoStep {
                    old_range,
                    old_text,
                    new_range,
                    new_text,
                };
                self.total_bytes += net.byte_len();
                dst.push_back(net);
            } else {
                self.clear();
            }
        }
        self.enforce_bounds();
        self.set_tip_hash(new_rope);
    }

    pub(super) fn apply_step(
        &mut self,
        op: LiveHistoryOp,
        current: &Rope,
    ) -> Option<(Rope, usize)> {
        if self.tip_hash.is_some_and(|h| h != hash_rope(current)) {
            self.clear();
            self.set_tip_hash(current);
            return None;
        }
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
        if !rope_matches_slice(current, match_range, match_text) {
            self.clear();
            self.set_tip_hash(current);
            return None;
        }
        let mut next = current.clone();
        next.replace(match_range.clone(), replacement);
        if is_undo {
            self.redos.push_back(step);
        } else {
            self.undos.push_back(step);
        }
        self.coalesce_open = false;
        self.set_tip_hash(&next);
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

fn rope_matches_slice(rope: &Rope, range: &Range<usize>, expected: &str) -> bool {
    range.start <= range.end
        && range.end <= rope.len()
        && rope.floor_char_boundary(range.start) == range.start
        && rope.floor_char_boundary(range.end) == range.end
        && rope.slice(range.clone()).bytes().eq(expected.bytes())
}

fn consume_matching_steps(
    src: &mut VecDeque<UndoStep>,
    is_undo: bool,
    old_rope: &Rope,
    new_rope: &Rope,
    total_bytes: &mut usize,
) -> bool {
    let mut sim = old_rope.clone();
    let mut popped = Vec::new();
    while let Some(step) = src.pop_back() {
        let (range, expected, replacement) = if is_undo {
            (&step.new_range, &step.new_text, &step.old_text)
        } else {
            (&step.old_range, &step.old_text, &step.new_text)
        };
        if !rope_matches_slice(&sim, range, expected) {
            src.push_back(step);
            break;
        }
        sim.replace(range.clone(), replacement);
        *total_bytes = total_bytes.saturating_sub(step.byte_len());
        popped.push(step);
        if rope_eq(&sim, new_rope) {
            return true;
        }
    }
    while let Some(step) = popped.pop() {
        *total_bytes += step.byte_len();
        src.push_back(step);
    }
    false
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
        Copy => C::Copy, Cut => C::Copy,
        Undo => C::History(LiveHistoryOp::Undo), Redo => C::History(LiveHistoryOp::Redo))
}
