//! The place of an open line comment. It follows its code when the file changes.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use sage_domain::editor::{DiffLine, FileDiff};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use std::sync::Arc;

use super::diff_model::{DiffSide, PreparedDiff, PreparedDiffRow};
use super::diff_patch::PreparedPatch;

const LINES_AROUND: usize = 2;
const FOLLOW_TIME_LIMIT: Duration = Duration::from_millis(20);

enum CommentDiffSnapshot {
    Owned(FileDiff),
    Shared(Arc<PreparedPatch>),
}

impl CommentDiffSnapshot {
    fn as_file_diff(&self) -> &FileDiff {
        match self {
            Self::Owned(diff) => diff,
            Self::Shared(patch) => patch.file_diff(),
        }
    }
}

fn number_on(side: DiffSide, line: &DiffLine) -> Option<u32> {
    match side {
        DiffSide::Old => line.old_line,
        DiffSide::New => line.new_line,
    }
}

fn lines_of(side: DiffSide, diff: &FileDiff) -> Vec<&DiffLine> {
    let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
    lines
        .filter(|line| number_on(side, line).is_some())
        .collect()
}

fn has_lines(diff: &FileDiff) -> bool {
    !diff.binary && !diff.hunks.is_empty()
}

pub(crate) struct LineComment {
    pub(crate) row: usize,
    pub(crate) line: u32,
    lines_before: u32,
    code_before: Option<Vec<String>>,
    lines_before_changed: bool,
    lines_changed: bool,
    side: DiffSide,
    code: String,
    seen: String,
    last_diff: Option<CommentDiffSnapshot>,
    followed: bool,
}

impl LineComment {
    pub(crate) fn at_row(prepared: &PreparedDiff, row: usize) -> Option<Self> {
        Self::at_rows(prepared, row, row)
    }

    /// Takes in every line from the commented ones to `row`.
    pub(crate) fn extended_to(&self, prepared: &PreparedDiff, row: usize) -> Option<Self> {
        let mut rows = prepared.rows.iter();
        let top = rows.position(|shown| self.is_about(shown))?;
        Self::at_rows(prepared, top.min(row), self.row.max(row))
    }

    fn at_rows(prepared: &PreparedDiff, top: usize, row: usize) -> Option<Self> {
        let (side, line) = prepared.rows.get(row)?.comment_target()?;
        let mut before = prepared.rows.get(top..row)?.iter();
        let first_line = before.find_map(|shown| shown.line_on(side));
        let lines_before = first_line.map_or(0, |first| line.saturating_sub(first));
        let first = top.saturating_sub(LINES_AROUND);
        let mut seen = String::new();
        let shown = prepared.rows.iter().enumerate();
        for (ix, shown) in shown.take(row + LINES_AROUND + 1).skip(first) {
            let mark = if (top..=row).contains(&ix) { '>' } else { ' ' };
            for (sign, text) in shown.signed_lines() {
                let _ = writeln!(seen, "{mark} {sign}{text}");
            }
        }
        Some(Self {
            row,
            line,
            lines_before,
            code_before: None,
            lines_before_changed: false,
            lines_changed: false,
            side,
            code: prepared.row_raw_text(row)?,
            seen,
            last_diff: None,
            followed: false,
        })
    }

    pub(crate) fn is_about(&self, row: &PreparedDiffRow) -> bool {
        let line = row.line_on(self.side);
        line.is_some_and(|line| (self.first_line()..=self.line).contains(&line))
    }

    const fn first_line(&self) -> u32 {
        self.line.saturating_sub(self.lines_before)
    }

    /// `6`, or `6-8` for several lines.
    pub(crate) fn lines(&self) -> String {
        match self.lines_before {
            0 => self.line.to_string(),
            _ => format!("{}-{}", self.first_line(), self.line),
        }
    }

    fn code_before_in(&self, lines: &[&DiffLine]) -> Vec<String> {
        let before = self.first_line()..self.line;
        let is_before = |line: &&&DiffLine| {
            number_on(self.side, line).is_some_and(|line| before.contains(&line))
        };
        let lines = lines.iter().filter(is_before);
        lines.map(|line| line.text.clone()).collect()
    }

    /// Finds the commented line of `old` in `new`. A line that is gone leaves the comment where
    /// it stood.
    pub(crate) fn follow(&mut self, old: Option<FileDiff>, new: Option<&FileDiff>) {
        let snapshot = old
            .filter(has_lines)
            .map(CommentDiffSnapshot::Owned)
            .or_else(|| self.last_diff.take());
        self.follow_snapshot(snapshot, new);
    }

    /// Zero-clone variant of [`Self::follow`] for callers holding `Arc<PreparedPatch>`.
    pub(crate) fn follow_patch(&mut self, old: Option<Arc<PreparedPatch>>, new: Option<&FileDiff>) {
        let snapshot = old
            .filter(|patch| has_lines(patch.file_diff()))
            .map(CommentDiffSnapshot::Shared)
            .or_else(|| self.last_diff.take());
        self.follow_snapshot(snapshot, new);
    }

    fn follow_snapshot(&mut self, old: Option<CommentDiffSnapshot>, new: Option<&FileDiff>) {
        let Some(old) = old else {
            return;
        };
        let after = new.filter(|diff| has_lines(diff));
        let after = after.map(|diff| lines_of(self.side, diff));
        let Some(after) = after.filter(|lines| !lines.is_empty()) else {
            self.last_diff = Some(old);
            return;
        };
        let before = lines_of(self.side, old.as_file_diff());
        let at = |line: &&DiffLine| number_on(self.side, line) == Some(self.line);
        let Some(index) = before.iter().position(at) else {
            return;
        };
        let code_before = self.code_before.take();
        let code_before = code_before.unwrap_or_else(|| self.code_before_in(&before));
        let texts_before: Vec<_> = before.iter().map(|line| line.text.as_str()).collect();
        let texts_after: Vec<_> = after.iter().map(|line| line.text.as_str()).collect();
        let steps = capture_diff_slices_deadline(
            Algorithm::Myers,
            &texts_before,
            &texts_after,
            Some(Instant::now() + FOLLOW_TIME_LIMIT),
        );
        let step = steps.iter().find(|step| step.old_range().contains(&index));
        let is_kept = matches!(step, Some(DiffOp::Equal { .. }));
        let next = step.map_or(index, |step| {
            let (old, new) = (step.old_range(), step.new_range());
            new.start + (index - old.start).min(new.len().saturating_sub(1))
        });
        let line = after[next.min(after.len() - 1)];
        if let Some(new_line) = line.new_line {
            (self.side, self.line) = (DiffSide::New, new_line);
        } else {
            self.line = line.old_line.unwrap_or(self.line);
        }
        self.lines_before_changed = self.code_before_in(&after) != code_before;
        self.code_before = Some(code_before);
        self.lines_changed = line.text != self.code || is_kept == self.lines_changed;
        self.followed = true;
    }

    /// Puts the comment on the row that shows its line. Returns the row it left when it followed
    /// a change of the file.
    pub(crate) fn place(&mut self, prepared: &PreparedDiff) -> Option<usize> {
        let left = self.row;
        let on_line = |row: &PreparedDiffRow| row.line_on(self.side) == Some(self.line);
        self.row = prepared
            .rows
            .iter()
            .position(on_line)
            .unwrap_or_else(|| left.min(prepared.rows.len().saturating_sub(1)));
        std::mem::take(&mut self.followed).then_some(left)
    }

    pub(crate) fn hidden_in(&self, prepared: &PreparedDiff) -> Option<u32> {
        prepared.rows.iter().find_map(|row| match row {
            PreparedDiffRow::Fold { first_line, hidden }
                if (*first_line..)
                    .zip(0..*hidden)
                    .any(|(line, _)| line == self.line) =>
            {
                Some(*first_line)
            }
            _ => None,
        })
    }

    pub(crate) fn lines_changed(&self) -> bool {
        self.lines_changed || self.lines_before_changed || self.last_diff.is_some()
    }

    /// The text to send, with the lines the person saw when these are no longer there.
    pub(crate) fn message(&self, body: &str) -> String {
        if !self.lines_changed() || body.trim().is_empty() {
            return body.to_owned();
        }
        let seen = &self.seen;
        format!("The lines changed while this comment was written. It is about:\n{seen}\n{body}")
    }
}
