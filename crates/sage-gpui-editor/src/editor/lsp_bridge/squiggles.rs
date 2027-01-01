use std::collections::HashMap;
use std::ops::Range;

use gpui_base::input::RopeExt as _;
use gpui_component::Rope;
use lsp_types::{Diagnostic, DiagnosticSeverity};
use sage_lsp::{DiagnosticSource, StoredDiagnostic};

use super::definitions::utf16_position_to_offset;
use crate::editor::code_tab_follow::{changed_ranges_rope, moved};

#[derive(Default)]
pub(super) struct Squiggles {
    text: Rope,
    shown: Vec<(StoredDiagnostic, Range<usize>)>,
}

impl Squiggles {
    pub(super) fn follow_text(&mut self, text: &Rope) -> bool {
        let before = std::mem::replace(&mut self.text, text.clone());
        if before.len() == 0 {
            self.shown.clear();
            return false;
        }
        if self.shown.is_empty() {
            return true;
        }
        let (old, new) = changed_ranges_rope(&before, text);
        for (_, at) in &mut self.shown {
            if at.end > old.start {
                at.start = moved(at.start, &old, &new);
                at.end = moved(at.end, &old, &new).max(at.start);
            }
        }
        true
    }

    pub(super) fn take(&mut self, stored: Vec<StoredDiagnostic>) {
        let mut before: HashMap<DiagnosticSource, Vec<_>> = HashMap::new();
        for item in self.shown.drain(..) {
            before.entry(item.0.source).or_default().push(item);
        }
        let mut next: HashMap<DiagnosticSource, Vec<_>> = HashMap::new();
        for item in stored {
            next.entry(item.source).or_default().push(item);
        }
        for (source, items) in next {
            let old = before.remove(&source).unwrap_or_default();
            if old.iter().map(|(item, _)| item).eq(&items) {
                self.shown.extend(old);
            } else {
                let text = &self.text;
                let placed = items.into_iter().map(|item| {
                    let at = visible_range(text, &item.diagnostic.range);
                    (item, at)
                });
                self.shown.extend(placed);
            }
        }
        self.shown.sort_by_key(|(_, at)| (at.start, at.end));
    }

    pub(super) fn diagnostics(&self) -> impl Iterator<Item = Diagnostic> {
        let drawn = self.shown.iter().filter(|(_, at)| !at.is_empty());
        drawn.map(|(item, at)| {
            let mut diagnostic = item.diagnostic.clone();
            diagnostic.range.start = self.text.offset_to_position(at.start);
            diagnostic.range.end = self.text.offset_to_position(at.end);
            diagnostic.severity.get_or_insert(DiagnosticSeverity::ERROR);
            diagnostic
        })
    }

    pub(super) fn marks(&self) -> impl Iterator<Item = (Range<usize>, Option<DiagnosticSeverity>)> {
        let shown = self.shown.iter();
        shown.map(|(item, at)| (at.clone(), item.diagnostic.severity))
    }
}

fn visible_range(text: &Rope, range: &lsp_types::Range) -> Range<usize> {
    let start = utf16_position_to_offset(text, &range.start);
    let end = utf16_position_to_offset(text, &range.end).max(start);
    if start < end {
        return start..end;
    }
    let is_drawn = |c: &char| !matches!(c, '\n' | '\r');
    if let Some(next) = text.chars_at(start).next().filter(is_drawn) {
        return start..start + next.len_utf8();
    }
    let previous = text.chars_at(start).reversed().next().filter(is_drawn);
    start - previous.map_or(0, char::len_utf8)..start
}
