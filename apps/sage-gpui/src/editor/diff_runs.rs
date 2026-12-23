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

pub(super) fn build_split_pairs(lines: &[DiffLine]) -> Vec<(Option<&DiffLine>, Option<&DiffLine>)> {
    let mut rows = Vec::new();
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].kind == "removed" {
            let rem_start = idx;
            while idx < lines.len() && lines[idx].kind == "removed" {
                idx += 1;
            }
            let add_start = idx;
            while idx < lines.len() && lines[idx].kind == "added" {
                idx += 1;
            }
            let (rems, adds) = (&lines[rem_start..add_start], &lines[add_start..idx]);
            for offset in 0..rems.len().max(adds.len()) {
                rows.push((rems.get(offset), adds.get(offset)));
            }
        } else if lines[idx].kind == "added" {
            rows.push((None, Some(&lines[idx])));
            idx += 1;
        } else {
            rows.push((Some(&lines[idx]), Some(&lines[idx])));
            idx += 1;
        }
    }
    rows
}

pub(super) fn build_unified_pairs(lines: &[DiffLine]) -> Vec<(&DiffLine, Option<&DiffLine>)> {
    let mut out = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].kind == "removed" {
            let rem_start = idx;
            while idx < lines.len() && lines[idx].kind == "removed" {
                idx += 1;
            }
            let add_start = idx;
            while idx < lines.len() && lines[idx].kind == "added" {
                idx += 1;
            }
            let (rems, adds) = (&lines[rem_start..add_start], &lines[add_start..idx]);
            for (i, line) in rems.iter().enumerate() {
                out.push((line, adds.get(i)));
            }
            for (i, line) in adds.iter().enumerate() {
                out.push((line, rems.get(i)));
            }
        } else {
            out.push((&lines[idx], None));
            idx += 1;
        }
    }
    out
}
