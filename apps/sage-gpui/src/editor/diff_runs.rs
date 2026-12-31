//! Leaf diff primitives (`DiffLineKind`, run splitting, and hunk line helpers) shared downward
//! across `diff_patch`, `diff_project`, `diff_syntax`, `change_marks`, and `change_peek`.

use std::ops::Range;

use sage_domain::editor::DiffLine;

pub(super) const CONTEXT_LINES: usize = 3;
pub(super) const MIN_FOLDED_LINES: usize = 5;
pub(crate) const MAX_DIFF_RENDER_LINE_CHARS: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Added,
    Removed,
    Context,
}

impl DiffLineKind {
    pub(super) fn from_str(raw: &str) -> Self {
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

pub(super) fn is_changed(line: &DiffLine) -> bool {
    matches!(line.kind.as_str(), "added" | "removed")
}

pub(super) fn split_runs(lines: &[DiffLine]) -> Vec<(bool, Range<usize>)> {
    let mut runs: Vec<(bool, Range<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let changed = is_changed(line)
            || (line.kind == "meta" && runs.last().is_some_and(|(changed, _)| *changed));
        match runs.last_mut() {
            Some((last, range)) if *last == changed => range.end = idx + 1,
            _ => runs.push((changed, idx..idx + 1)),
        }
    }
    runs
}

/// The line of the new file where a run of changes stands. For removed lines it is the line after
/// them, or the last line of the file.
pub(super) fn first_new_line(lines: &[DiffLine], run: &Range<usize>) -> u32 {
    lines[run.start..]
        .iter()
        .find_map(|line| line.new_line)
        .or_else(|| {
            lines[..run.start]
                .iter()
                .rev()
                .find_map(|line| line.new_line)
        })
        .unwrap_or(1)
}
