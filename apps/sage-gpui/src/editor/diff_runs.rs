//! Splits the lines of a diff hunk into changes and the unchanged lines between them, and decides
//! which unchanged lines stay folded.

use std::collections::BTreeSet;
use std::ops::Range;

use sage_domain::editor::DiffLine;

const CONTEXT_LINES: usize = 3;
const MIN_FOLDED_LINES: usize = 5;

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

pub(super) fn folded_part(
    lines: &[DiffLine],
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

fn lines_of_side<'a>(lines: &'a [DiffLine], kind: &str) -> &'a [DiffLine] {
    let is_other =
        |(idx, line): (usize, &DiffLine)| line.kind != kind && (idx == 0 || line.kind != "meta");
    let end = lines.iter().enumerate().position(is_other);
    &lines[..end.unwrap_or(lines.len())]
}

pub(super) fn build_split_pairs(lines: &[DiffLine]) -> Vec<(Option<&DiffLine>, Option<&DiffLine>)> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while let Some(line) = lines.get(idx) {
        let removed = lines_of_side(&lines[idx..], "removed");
        let added = lines_of_side(&lines[idx + removed.len()..], "added");
        let height = removed.len().max(added.len());
        if height == 0 {
            rows.push((Some(line), Some(line)));
        }
        rows.extend((0..height).map(|offset| (removed.get(offset), added.get(offset))));
        idx += (removed.len() + added.len()).max(1);
    }
    rows
}

pub(super) fn build_unified_pairs(lines: &[DiffLine]) -> Vec<(&DiffLine, Option<&DiffLine>)> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while let Some(line) = lines.get(idx) {
        let removed = lines_of_side(&lines[idx..], "removed");
        let added = lines_of_side(&lines[idx + removed.len()..], "added");
        if removed.is_empty() && added.is_empty() {
            rows.push((line, None));
        }
        for (side, other) in [(removed, added), (added, removed)] {
            rows.extend(
                side.iter()
                    .enumerate()
                    .map(|(i, line)| (line, other.get(i))),
            );
        }
        idx += (removed.len() + added.len()).max(1);
    }
    rows
}
