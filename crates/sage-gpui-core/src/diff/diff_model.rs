//! Public diff model facade re-exporting `PreparedPatch`, `PreparedDiff`, and convenience
//! builders over strictly acyclic `diff_runs` -> `diff_patch` -> `diff_project` layers (`#1433`).

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui::SharedString;
use sage_domain::editor::{DiffHunk, FileDiff};
use similar::TextDiff;

use crate::runtime::diff_line;

pub use super::diff_patch::{PreparedPatch, load_or_prepare_patch, word_diff_compute_count};
use super::diff_patch::{is_whole_file_hunks, prepare_hunks};
use super::diff_project::line_kind_sign;
pub use super::diff_project::{
    DiffSide, PreparedChange, PreparedDiff, PreparedDiffRow, PreparedSplitCell,
};
pub use super::diff_runs::DiffLineKind;
pub(crate) use super::diff_runs::MAX_DIFF_RENDER_LINE_CHARS;

pub const MAX_DIFF_LINES: usize = 2_000;
pub const DIFF_CHUNK_STEP: usize = 500;
pub const MAX_TEXT_DIFF_BYTES: usize = 2 * 1024 * 1024;

impl PreparedDiff {
    pub fn build(diff: &FileDiff, split_mode: bool, max_lines: usize) -> Self {
        let (hunks, additions, deletions, max_chars) = prepare_hunks(&diff.hunks);
        Self::project_hunks(
            &hunks,
            diff.truncated,
            false,
            additions,
            deletions,
            max_chars,
            split_mode,
            max_lines,
            None,
        )
    }

    /// Folds the unchanged lines between changes, except the folds that start at a line in
    /// `open_folds`. Opened lines still respect `max_lines`.
    pub fn build_folded(
        diff: &FileDiff,
        split_mode: bool,
        max_lines: usize,
        open_folds: &BTreeSet<u32>,
    ) -> Self {
        let (hunks, additions, deletions, max_chars) = prepare_hunks(&diff.hunks);
        Self::project_hunks(
            &hunks,
            diff.truncated,
            is_whole_file_hunks(&diff.hunks),
            additions,
            deletions,
            max_chars,
            split_mode,
            max_lines,
            Some(open_folds),
        )
    }

    pub fn prepare_loaded_patch(
        patch: &Result<Arc<PreparedPatch>, String>,
        split_mode: bool,
        max_lines: usize,
        open_folds: &BTreeSet<u32>,
    ) -> Option<Self> {
        patch
            .as_ref()
            .ok()
            .filter(|p| !p.is_empty_or_binary())
            .map(|p| Self::project(p, split_mode, max_lines, Some(open_folds)))
    }

    /// Builds a single-hunk unified line diff between two texts (Artifact drafts); more than
    /// `max_lines` changes end in the display-cap banner.
    pub fn from_texts(original: &str, edited: &str, max_lines: usize) -> Self {
        if original.len().saturating_add(edited.len()) > MAX_TEXT_DIFF_BYTES {
            let message = "Inline text diff skipped (combined size exceeds 2 MiB limit).";
            return Self {
                rows: vec![PreparedDiffRow::Banner {
                    message: message.into(),
                }],
                changes: Vec::new(),
                split: false,
                max_chars: 0,
                additions: 0,
                deletions: 0,
                hit_cap: false,
            };
        }
        let lines = TextDiff::from_lines(original, edited)
            .iter_all_changes()
            .take(max_lines.saturating_add(1))
            .map(|change| diff_line(change, true))
            .collect();
        let hunk = DiffHunk {
            header: String::new(),
            lines,
        };
        let (hunks, additions, deletions, max_chars) = prepare_hunks(std::slice::from_ref(&hunk));
        Self::project_hunks(
            &hunks, false, false, additions, deletions, max_chars, false, max_lines, None,
        )
    }

    pub fn estimated_bytes(&self) -> usize {
        self.rows.len() * std::mem::size_of::<PreparedDiffRow>()
            + self.changes.len() * std::mem::size_of::<PreparedChange>()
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

impl PreparedDiffRow {
    pub fn comment_target(&self) -> Option<(DiffSide, u32)> {
        match self {
            Self::Unified {
                kind: DiffLineKind::Removed,
                old_line,
                ..
            } => Some((DiffSide::Old, (*old_line)?)),
            Self::Unified {
                old_line, new_line, ..
            } => Some((DiffSide::New, new_line.or(*old_line)?)),
            Self::Split { left, right, .. } => {
                let (side, cell) = match right {
                    Some(right) => (DiffSide::New, right),
                    None => (DiffSide::Old, left.as_ref()?),
                };
                Some((side, cell.line_no?))
            }
            Self::Banner { .. } | Self::HunkHeader { .. } | Self::Fold { .. } => None,
        }
    }

    pub fn line_on(&self, side: DiffSide) -> Option<u32> {
        match (self, side) {
            (Self::Unified { old_line, .. }, DiffSide::Old) => *old_line,
            (Self::Unified { new_line, .. }, DiffSide::New) => *new_line,
            (Self::Split { left: cell, .. }, DiffSide::Old)
            | (Self::Split { right: cell, .. }, DiffSide::New) => cell.as_ref()?.line_no,
            _ => None,
        }
    }

    /// The code of this row as a diff shows it, the old side first.
    pub fn signed_lines(&self) -> Vec<(char, &SharedString)> {
        match self {
            Self::Unified { kind, raw_text, .. } => vec![(line_kind_sign(*kind), raw_text)],
            Self::Split { left, right, .. } => {
                let old = left
                    .iter()
                    .filter(|cell| cell.kind != DiffLineKind::Context);
                let cells = old.chain(right);
                cells
                    .map(|cell| (line_kind_sign(cell.kind), &cell.raw_text))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}
