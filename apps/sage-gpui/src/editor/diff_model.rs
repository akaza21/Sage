//! Precomputed, render-ready diff rows with one-time word-level emphasis (`similar::TextDiff`).
//!
//! Shared by Editor `DiffTabView`, the Agent right-pane Changes diff, and Artifact draft diffs
//! so `render()` performs zero `TextDiff` allocations and virtualizes visible rows.

use std::collections::BTreeSet;
use std::ops::Range;

use gpui::SharedString;
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use similar::{ChangeTag, TextDiff};

use super::diff_runs::{build_split_pairs, build_unified_pairs, folded_part, split_runs};

const MAX_WORD_DIFF_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Added,
    Removed,
    Context,
}

impl DiffLineKind {
    fn from_str(raw: &str) -> Self {
        match raw {
            "added" => Self::Added,
            "removed" => Self::Removed,
            _ => Self::Context,
        }
    }

    pub(super) fn is_added(self) -> Option<bool> {
        match self {
            Self::Added => Some(true),
            Self::Removed => Some(false),
            Self::Context => None,
        }
    }
}

/// Side of a diff a line comment anchors to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSide {
    Old,
    New,
}

#[derive(Debug, Clone)]
pub struct PreparedSplitCell {
    pub line_no: Option<u32>,
    pub kind: DiffLineKind,
    pub spans: Vec<(bool, SharedString)>,
    pub raw_text: SharedString,
}

#[derive(Debug, Clone)]
pub enum PreparedDiffRow {
    Banner {
        message: SharedString,
    },
    HunkHeader {
        header: SharedString,
    },
    Fold {
        first_line: u32,
        hidden: usize,
    },
    Unified {
        row_key: usize,
        old_line: Option<u32>,
        new_line: Option<u32>,
        kind: DiffLineKind,
        spans: Vec<(bool, SharedString)>,
        raw_text: SharedString,
    },
    Split {
        row_key: usize,
        left: Option<PreparedSplitCell>,
        right: Option<PreparedSplitCell>,
    },
}

/// One run of changed lines: the rows that show it, and its lines in the diff it came from.
#[derive(Debug, Clone)]
pub struct PreparedChange {
    pub rows: Range<usize>,
    pub hunk: usize,
    pub lines: Range<usize>,
    pub fully_shown: bool,
}

#[derive(Debug, Clone)]
pub struct PreparedDiff {
    pub rows: Vec<PreparedDiffRow>,
    pub changes: Vec<PreparedChange>,
    pub split: bool,
    pub max_chars: usize,
    pub additions: usize,
    pub deletions: usize,
}

impl PreparedDiff {
    pub fn build(diff: &FileDiff, split_mode: bool, max_lines: usize) -> Self {
        Self::build_hunks(&diff.hunks, diff.truncated, split_mode, max_lines, None)
    }

    /// Folds the unchanged lines between changes, except the folds that start at a line in
    /// `open_folds`. Opened lines do not count towards `max_lines`.
    pub fn build_folded(
        diff: &FileDiff,
        split_mode: bool,
        max_lines: usize,
        open_folds: &BTreeSet<u32>,
    ) -> Self {
        Self::build_hunks(
            &diff.hunks,
            diff.truncated,
            split_mode,
            max_lines,
            Some(open_folds),
        )
    }

    /// Builds a single-hunk unified line diff between two texts (Artifact drafts); more than
    /// `max_lines` changes end in the display-cap banner.
    pub fn from_texts(original: &str, edited: &str, max_lines: usize) -> Self {
        let lines = TextDiff::from_lines(original, edited)
            .iter_all_changes()
            .take(max_lines.saturating_add(1))
            .map(|change| DiffLine {
                kind: match change.tag() {
                    ChangeTag::Equal => "context",
                    ChangeTag::Insert => "added",
                    ChangeTag::Delete => "removed",
                }
                .to_owned(),
                old_line: change.old_index().map(line_number),
                new_line: change.new_index().map(line_number),
                text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
            })
            .collect();
        let hunk = DiffHunk {
            header: String::new(),
            lines,
        };
        Self::build_hunks(std::slice::from_ref(&hunk), false, false, max_lines, None)
    }

    fn build_hunks(
        hunks: &[DiffHunk],
        truncated: bool,
        split_mode: bool,
        max_lines: usize,
        open_folds: Option<&BTreeSet<u32>>,
    ) -> Self {
        let (additions, deletions) = count_hunk_stats(hunks);
        let mut out = RowBuilder {
            diff: Self {
                rows: Vec::new(),
                changes: Vec::new(),
                split: split_mode,
                max_chars: 0,
                additions,
                deletions,
            },
            next_key: 0,
            lines_left: max_lines,
            hit_cap: false,
        };
        if truncated {
            out.diff.rows.push(PreparedDiffRow::Banner {
                message: SharedString::from("Diff output was truncated at the safety limit."),
            });
        }
        let whole_file = open_folds.is_some()
            && matches!(hunks, [hunk] if hunk.lines.first().is_some_and(|line| {
                line.old_line.or(line.new_line) == Some(1)
            }));
        for (hunk_ix, hunk) in hunks.iter().enumerate() {
            if out.lines_left == 0 {
                out.hit_cap = true;
                break;
            }
            if !whole_file {
                out.diff.rows.push(PreparedDiffRow::HunkHeader {
                    header: SharedString::from(hunk.header.clone()),
                });
            }
            for (changed, run) in split_runs(&hunk.lines) {
                if changed {
                    let first_row = out.diff.rows.len();
                    out.push_lines(&hunk.lines[run.clone()]);
                    if out.diff.rows.len() > first_row {
                        out.diff.changes.push(PreparedChange {
                            rows: first_row..out.diff.rows.len(),
                            hunk: hunk_ix,
                            lines: run,
                            fully_shown: !out.hit_cap,
                        });
                    }
                    continue;
                }
                let fold = open_folds.and_then(|open| folded_part(&hunk.lines, &run, open));
                let Some((first_line, hidden)) = fold else {
                    if open_folds.is_some() {
                        out.lines_left = out.lines_left.saturating_add(run.len());
                    }
                    out.push_lines(&hunk.lines[run]);
                    continue;
                };
                out.push_lines(&hunk.lines[run.start..hidden.start]);
                out.next_key += hidden.len();
                out.diff.rows.push(PreparedDiffRow::Fold {
                    first_line,
                    hidden: hidden.len(),
                });
                out.push_lines(&hunk.lines[hidden.end..run.end]);
            }
        }
        if out.hit_cap {
            out.diff.rows.push(PreparedDiffRow::Banner {
                message: SharedString::from(format!(
                    "Showing first {max_lines} diff lines (display cap reached)."
                )),
            });
        }
        out.diff
    }

    pub fn row_raw_text(&self, idx: usize) -> Option<String> {
        match self.rows.get(idx)? {
            PreparedDiffRow::Unified { raw_text, .. } => Some(raw_text.to_string()),
            PreparedDiffRow::Split { left, right, .. } => right
                .as_ref()
                .or(left.as_ref())
                .map(|c| c.raw_text.to_string()),
            PreparedDiffRow::HunkHeader { header } => Some(header.to_string()),
            PreparedDiffRow::Banner { .. } | PreparedDiffRow::Fold { .. } => None,
        }
    }
}

struct RowBuilder {
    diff: PreparedDiff,
    next_key: usize,
    lines_left: usize,
    hit_cap: bool,
}

impl RowBuilder {
    fn take_line(&mut self) -> Option<usize> {
        if self.lines_left == 0 {
            self.hit_cap = true;
            return None;
        }
        self.lines_left -= 1;
        self.next_key += 1;
        Some(self.next_key - 1)
    }

    fn spans(
        &mut self,
        line: &DiffLine,
        kind: DiffLineKind,
        peer: Option<&DiffLine>,
    ) -> Vec<(bool, SharedString)> {
        self.diff.max_chars = self.diff.max_chars.max(line.text.chars().count());
        compute_word_spans(&line.text, peer.map(|p| p.text.as_str()), kind.is_added())
    }

    fn split_cell(
        &mut self,
        line: &DiffLine,
        line_no: Option<u32>,
        peer: Option<&DiffLine>,
    ) -> PreparedSplitCell {
        let kind = DiffLineKind::from_str(&line.kind);
        PreparedSplitCell {
            line_no,
            kind,
            spans: self.spans(line, kind, peer),
            raw_text: SharedString::from(line.text.clone()),
        }
    }

    fn push_lines(&mut self, lines: &[DiffLine]) {
        if self.diff.split {
            for (left, right) in build_split_pairs(lines) {
                let Some(row_key) = self.take_line() else {
                    return;
                };
                let left_peer = right.filter(|r| r.kind == "added");
                let right_peer = left.filter(|l| l.kind == "removed");
                let row = PreparedDiffRow::Split {
                    row_key,
                    left: left.map(|l| self.split_cell(l, l.old_line, left_peer)),
                    right: right.map(|r| self.split_cell(r, r.new_line, right_peer)),
                };
                self.diff.rows.push(row);
            }
        } else {
            for (line, peer) in build_unified_pairs(lines) {
                let Some(row_key) = self.take_line() else {
                    return;
                };
                let kind = DiffLineKind::from_str(&line.kind);
                let row = PreparedDiffRow::Unified {
                    row_key,
                    old_line: line.old_line,
                    new_line: line.new_line,
                    kind,
                    spans: self.spans(line, kind, peer),
                    raw_text: SharedString::from(line.text.clone()),
                };
                self.diff.rows.push(row);
            }
        }
    }
}

impl PreparedDiffRow {
    /// `(side, 1-based line)` a line comment on this row targets: removed lines anchor to the old
    /// side, every other line to the new side.
    pub fn comment_target(&self) -> Option<(DiffSide, u32)> {
        match self {
            Self::Unified {
                kind: DiffLineKind::Removed,
                old_line,
                ..
            } => Some((DiffSide::Old, old_line.unwrap_or(1))),
            Self::Unified {
                old_line, new_line, ..
            } => Some((DiffSide::New, new_line.or(*old_line).unwrap_or(1))),
            Self::Split { left, right, .. } => {
                let (side, cell) = match right {
                    Some(right) => (DiffSide::New, right),
                    None => (DiffSide::Old, left.as_ref()?),
                };
                Some((side, cell.line_no.unwrap_or(1)))
            }
            Self::Banner { .. } | Self::HunkHeader { .. } | Self::Fold { .. } => None,
        }
    }

    pub(super) fn line_on(&self, side: DiffSide) -> Option<u32> {
        match (self, side) {
            (Self::Unified { old_line, .. }, DiffSide::Old) => *old_line,
            (Self::Unified { new_line, .. }, DiffSide::New) => *new_line,
            (Self::Split { left: cell, .. }, DiffSide::Old)
            | (Self::Split { right: cell, .. }, DiffSide::New) => cell.as_ref()?.line_no,
            _ => None,
        }
    }

    /// The code of this row as a diff shows it, the old side first.
    pub(super) fn signed_lines(&self) -> Vec<(char, &SharedString)> {
        let sign = |kind: DiffLineKind| match kind {
            DiffLineKind::Added => '+',
            DiffLineKind::Removed => '-',
            DiffLineKind::Context => ' ',
        };
        match self {
            Self::Unified { kind, raw_text, .. } => vec![(sign(*kind), raw_text)],
            Self::Split { left, right, .. } => {
                let old = left
                    .iter()
                    .filter(|cell| cell.kind != DiffLineKind::Context);
                let cells = old.chain(right);
                cells
                    .map(|cell| (sign(cell.kind), &cell.raw_text))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

fn line_number(index: usize) -> u32 {
    u32::try_from(index.saturating_add(1)).unwrap_or(u32::MAX)
}

fn count_hunk_stats(hunks: &[DiffHunk]) -> (usize, usize) {
    hunks
        .iter()
        .flat_map(|h| &h.lines)
        .fold((0, 0), |(a, d), line| match line.kind.as_str() {
            "added" => (a + 1, d),
            "removed" => (a, d + 1),
            _ => (a, d),
        })
}

fn compute_word_spans(
    text: &str,
    peer: Option<&str>,
    is_add: Option<bool>,
) -> Vec<(bool, SharedString)> {
    let (Some(peer_text), Some(added)) = (peer, is_add) else {
        return vec![(false, SharedString::from(text.to_owned()))];
    };
    if text.len() > MAX_WORD_DIFF_BYTES || peer_text.len() > MAX_WORD_DIFF_BYTES {
        return vec![(false, SharedString::from(text.to_owned()))];
    }
    let (old, new, target_tag) = if added {
        (peer_text, text, ChangeTag::Insert)
    } else {
        (text, peer_text, ChangeTag::Delete)
    };
    let diff = TextDiff::from_words(old, new);
    let mut spans: Vec<(bool, String)> = Vec::new();
    for change in diff.iter_all_changes() {
        let tag = change.tag();
        if (added && tag == ChangeTag::Delete) || (!added && tag == ChangeTag::Insert) {
            continue;
        }
        let emphasized = tag == target_tag;
        if let Some((last_emph, last_text)) = spans.last_mut()
            && *last_emph == emphasized
        {
            last_text.push_str(change.value());
        } else {
            spans.push((emphasized, change.value().to_owned()));
        }
    }
    if spans.is_empty() || spans.len() > 64 {
        return vec![(false, SharedString::from(text.to_owned()))];
    }
    spans
        .into_iter()
        .map(|(e, s)| (e, SharedString::from(s)))
        .collect()
}
