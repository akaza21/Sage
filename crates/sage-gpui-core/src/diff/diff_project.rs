//! Diff row projection types (`DiffSide`, `PreparedDiff`, `PreparedDiffRow`, `PreparedSplitCell`,
//! `PreparedChange`) and zero-word-diff projectors over immutable `Arc<PreparedPatch>` (`#1433`).

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::SharedString;

use super::diff_patch::{
    PreparedHunk, PreparedLine, PreparedPatch, synthetic_hunk_header, whole_file_hunk_windows,
};
use super::diff_runs::{CONTEXT_LINES, DiffLineKind, MIN_FOLDED_LINES};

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
    pub spans: Arc<[(bool, SharedString)]>,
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
        spans: Arc<[(bool, SharedString)]>,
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
    pub hit_cap: bool,
}

impl PreparedDiff {
    /// Projects an immutable [`PreparedPatch`] into render-ready rows with zero `TextDiff` work.
    pub fn project(
        patch: &Arc<PreparedPatch>,
        split_mode: bool,
        max_lines: usize,
        open_folds: Option<&BTreeSet<u32>>,
    ) -> Self {
        let whole_file = open_folds.is_some() && patch.is_whole_file();
        Self::project_hunks(
            patch.hunks(),
            patch.file_diff().truncated,
            whole_file,
            patch.additions(),
            patch.deletions(),
            patch.max_chars(),
            split_mode,
            max_lines,
            open_folds,
        )
    }

    /// Projects a hunk-only view (standard 3-line context around changed runs) from either a
    /// hunk-only or whole-file [`PreparedPatch`] with zero repeat Git diffs or word-diff builds.
    pub fn project_hunks_only(
        patch: &Arc<PreparedPatch>,
        split_mode: bool,
        max_lines: usize,
    ) -> Self {
        if !patch.is_whole_file() {
            return Self::project(patch, split_mode, max_lines, None);
        }
        let Some(hunk) = patch.hunks().first() else {
            return Self {
                rows: Vec::new(),
                changes: Vec::new(),
                split: split_mode,
                max_chars: 0,
                additions: 0,
                deletions: 0,
                hit_cap: false,
            };
        };
        let mut out = RowBuilder::new(
            split_mode,
            max_lines,
            patch.max_chars(),
            patch.additions(),
            patch.deletions(),
            patch.file_diff().truncated,
        );
        for window in whole_file_hunk_windows(hunk) {
            if out.lines_left == 0 {
                out.hit_cap = true;
                break;
            }
            out.diff.rows.push(PreparedDiffRow::HunkHeader {
                header: synthetic_hunk_header(&hunk.lines[window.clone()]),
            });
            for (changed, run) in &hunk.runs {
                if run.end <= window.start || run.start >= window.end {
                    continue;
                }
                let clipped = run.start.max(window.start)..run.end.min(window.end);
                if *changed {
                    let first_row = out.diff.rows.len();
                    out.push_lines(&hunk.lines[clipped]);
                    if out.diff.rows.len() > first_row {
                        out.diff.changes.push(PreparedChange {
                            rows: first_row..out.diff.rows.len(),
                            hunk: 0,
                            lines: run.clone(),
                            fully_shown: !out.hit_cap,
                        });
                    }
                } else {
                    out.push_lines(&hunk.lines[clipped]);
                }
            }
        }
        out.finish(max_lines)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal row projector unifying cached patch and ephemeral diff builds"
    )]
    pub(super) fn project_hunks(
        hunks: &[PreparedHunk],
        truncated: bool,
        whole_file: bool,
        additions: usize,
        deletions: usize,
        max_chars: usize,
        split_mode: bool,
        max_lines: usize,
        open_folds: Option<&BTreeSet<u32>>,
    ) -> Self {
        let mut out = RowBuilder::new(
            split_mode, max_lines, max_chars, additions, deletions, truncated,
        );
        for (hunk_ix, hunk) in hunks.iter().enumerate() {
            if out.lines_left == 0 {
                out.hit_cap = true;
                break;
            }
            if !whole_file {
                out.diff.rows.push(PreparedDiffRow::HunkHeader {
                    header: hunk.header.clone(),
                });
            }
            for (changed, run) in &hunk.runs {
                if *changed {
                    let first_row = out.diff.rows.len();
                    out.push_lines(&hunk.lines[run.clone()]);
                    if out.diff.rows.len() > first_row {
                        out.diff.changes.push(PreparedChange {
                            rows: first_row..out.diff.rows.len(),
                            hunk: hunk_ix,
                            lines: run.clone(),
                            fully_shown: !out.hit_cap,
                        });
                    }
                    continue;
                }
                let fold = open_folds.and_then(|open| folded_part_prepared(&hunk.lines, run, open));
                let Some((first_line, hidden)) = fold else {
                    out.push_lines(&hunk.lines[run.clone()]);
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
        out.finish(max_lines)
    }
}

fn folded_part_prepared(
    lines: &[PreparedLine],
    run: &Range<usize>,
    open_folds: &BTreeSet<u32>,
) -> Option<(u32, Range<usize>)> {
    let start = run.start + if run.start == 0 { 0 } else { CONTEXT_LINES };
    let end = if run.end == lines.len() {
        run.end
    } else {
        run.end.saturating_sub(CONTEXT_LINES)
    };
    let first_line = lines.get(start)?.new_line?;
    (end >= start + MIN_FOLDED_LINES && !open_folds.contains(&first_line))
        .then_some((first_line, start..end))
}

fn prepared_side_block(lines: &[PreparedLine], want_added: bool) -> &[PreparedLine] {
    let is_other = |(idx, line): (usize, &PreparedLine)| {
        !line.matches_side(want_added) && (idx == 0 || !line.is_meta)
    };
    let end = lines.iter().enumerate().position(is_other);
    &lines[..end.unwrap_or(lines.len())]
}

fn build_split_prepared(
    lines: &[PreparedLine],
) -> Vec<(Option<&PreparedLine>, Option<&PreparedLine>)> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while let Some(line) = lines.get(idx) {
        let removed = prepared_side_block(&lines[idx..], false);
        let added = prepared_side_block(&lines[idx + removed.len()..], true);
        let height = removed.len().max(added.len());
        if height == 0 {
            rows.push((Some(line), Some(line)));
        }
        rows.extend((0..height).map(|offset| (removed.get(offset), added.get(offset))));
        idx += (removed.len() + added.len()).max(1);
    }
    rows
}

fn build_unified_prepared(lines: &[PreparedLine]) -> Vec<&PreparedLine> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while let Some(line) = lines.get(idx) {
        let removed = prepared_side_block(&lines[idx..], false);
        let added = prepared_side_block(&lines[idx + removed.len()..], true);
        if removed.is_empty() && added.is_empty() {
            rows.push(line);
        }
        rows.extend(removed.iter());
        rows.extend(added.iter());
        idx += (removed.len() + added.len()).max(1);
    }
    rows
}

struct RowBuilder {
    diff: PreparedDiff,
    next_key: usize,
    lines_left: usize,
    hit_cap: bool,
}

impl RowBuilder {
    fn new(
        split_mode: bool,
        max_lines: usize,
        max_chars: usize,
        additions: usize,
        deletions: usize,
        truncated: bool,
    ) -> Self {
        let mut diff = PreparedDiff {
            rows: Vec::new(),
            changes: Vec::new(),
            split: split_mode,
            max_chars,
            additions,
            deletions,
            hit_cap: false,
        };
        if truncated {
            diff.rows.push(PreparedDiffRow::Banner {
                message: SharedString::from("Diff output was truncated at the safety limit."),
            });
        }
        Self {
            diff,
            next_key: 0,
            lines_left: max_lines,
            hit_cap: false,
        }
    }

    fn finish(mut self, max_lines: usize) -> PreparedDiff {
        if self.hit_cap {
            self.diff.hit_cap = true;
            let message = format!("Showing first {max_lines} diff lines (display cap reached).");
            self.diff.rows.push(PreparedDiffRow::Banner {
                message: message.into(),
            });
        }
        self.diff
    }

    fn take_line(&mut self) -> Option<usize> {
        if self.lines_left == 0 {
            self.hit_cap = true;
            return None;
        }
        self.lines_left -= 1;
        self.next_key += 1;
        Some(self.next_key - 1)
    }

    fn split_cell(line: &PreparedLine, line_no: Option<u32>) -> PreparedSplitCell {
        PreparedSplitCell {
            line_no,
            kind: line.kind,
            spans: Arc::clone(&line.word_spans),
            raw_text: line.raw_text.clone(),
        }
    }

    fn push_lines(&mut self, lines: &[PreparedLine]) {
        if self.diff.split {
            for (left, right) in build_split_prepared(lines) {
                let Some(row_key) = self.take_line() else {
                    return;
                };
                let row = PreparedDiffRow::Split {
                    row_key,
                    left: left.map(|l| Self::split_cell(l, l.old_line)),
                    right: right.map(|r| Self::split_cell(r, r.new_line)),
                };
                self.diff.rows.push(row);
            }
        } else {
            for line in build_unified_prepared(lines) {
                let Some(row_key) = self.take_line() else {
                    return;
                };
                let row = PreparedDiffRow::Unified {
                    row_key,
                    old_line: line.old_line,
                    new_line: line.new_line,
                    kind: line.kind,
                    spans: Arc::clone(&line.word_spans),
                    raw_text: line.raw_text.clone(),
                };
                self.diff.rows.push(row);
            }
        }
    }
}

pub(super) fn line_kind_sign(kind: DiffLineKind) -> char {
    match kind {
        DiffLineKind::Added => '+',
        DiffLineKind::Removed => '-',
        DiffLineKind::Context => ' ',
    }
}
