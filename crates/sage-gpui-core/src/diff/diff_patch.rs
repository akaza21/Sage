//! Immutable, byte-accounted prepared diff patch (`#1433`) shared across Editor `DiffTabView`
//! and Agent right-pane diffs via `BackendRuntime::shared_diff_cache()`.
//!
//! Word-level emphasis (`similar::TextDiff::from_words`) is computed once per changed line pair
//! when constructing [`PreparedPatch`]. Layout switches (Unified <-> Split), fold expansion,
//! `Load more`, window splits, theme changes, and row selection project directly from
//! `Arc<PreparedPatch>` with zero Git calls and zero word-diff recomputations.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::SharedString;
use sage_core::error::AppResult;
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use similar::{ChangeTag, TextDiff};

use crate::runtime::{BackendRuntime, DiffCacheKey};

use super::diff_runs::{
    CONTEXT_LINES, DiffLineKind, MAX_DIFF_RENDER_LINE_CHARS, is_changed, split_runs,
};

const MAX_WORD_DIFF_BYTES: usize = 512;

static WORD_DIFF_COMPUTATIONS: AtomicU64 = AtomicU64::new(0);

/// Monotonic diagnostic counter of line-level word-diff computations performed across
/// [`PreparedPatch`] builds (for `#1433` zero-rebuild contract verification).
pub fn word_diff_compute_count() -> u64 {
    WORD_DIFF_COMPUTATIONS.load(Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedLine {
    pub(crate) kind: DiffLineKind,
    pub(crate) is_meta: bool,
    pub(crate) old_line: Option<u32>,
    pub(crate) new_line: Option<u32>,
    pub(crate) raw_text: SharedString,
    pub(crate) word_spans: Arc<[(bool, SharedString)]>,
}

impl PreparedLine {
    pub(crate) fn matches_side(&self, want_added: bool) -> bool {
        if want_added {
            self.kind == DiffLineKind::Added
        } else {
            self.kind == DiffLineKind::Removed
        }
    }

    fn estimated_bytes(&self) -> usize {
        let spans_bytes: usize = self
            .word_spans
            .iter()
            .map(|(_, s)| s.len() + std::mem::size_of::<(bool, SharedString)>())
            .sum();
        std::mem::size_of::<Self>() + self.raw_text.len() + spans_bytes
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedHunk {
    pub(crate) header: SharedString,
    pub(crate) lines: Vec<PreparedLine>,
    pub(crate) runs: Vec<(bool, Range<usize>)>,
}

impl PreparedHunk {
    fn estimated_bytes(&self) -> usize {
        let lines_bytes: usize = self.lines.iter().map(PreparedLine::estimated_bytes).sum();
        std::mem::size_of::<Self>()
            + self.header.len()
            + lines_bytes
            + self.runs.len() * std::mem::size_of::<(bool, Range<usize>)>()
    }
}

/// Immutable prepared diff data (`FileDiff` + one-time precomputed hunk runs & word spans),
/// shared across Editor Diff tabs and Agent right-pane diffs via `Arc<PreparedPatch>`.
#[derive(Debug)]
pub struct PreparedPatch {
    file_diff: FileDiff,
    hunks: Vec<PreparedHunk>,
    additions: usize,
    deletions: usize,
    max_chars: usize,
    whole_file: bool,
    byte_size: usize,
}

impl PreparedPatch {
    /// Builds an immutable `Arc<PreparedPatch>` from `file_diff`, computing changed runs and
    /// word-level emphasis spans once.
    pub fn from_file_diff(file_diff: FileDiff) -> Arc<Self> {
        let whole_file = is_whole_file_hunks(&file_diff.hunks);
        let (hunks, additions, deletions, max_chars) = if file_diff.binary {
            (Vec::new(), 0, 0, 0)
        } else {
            prepare_hunks(&file_diff.hunks)
        };
        let byte_size = estimate_file_diff_bytes(&file_diff)
            + hunks
                .iter()
                .map(PreparedHunk::estimated_bytes)
                .sum::<usize>()
            + std::mem::size_of::<Self>();
        Arc::new(Self {
            file_diff,
            hunks,
            additions,
            deletions,
            max_chars,
            whole_file,
            byte_size,
        })
    }

    pub fn file_diff(&self) -> &FileDiff {
        &self.file_diff
    }

    pub fn byte_size(&self) -> usize {
        self.byte_size
    }

    pub fn is_empty_or_binary(&self) -> bool {
        self.file_diff.binary || self.file_diff.hunks.is_empty()
    }

    pub fn additions(&self) -> usize {
        self.additions
    }

    pub fn deletions(&self) -> usize {
        self.deletions
    }

    pub fn max_chars(&self) -> usize {
        self.max_chars
    }

    pub fn is_whole_file(&self) -> bool {
        self.whole_file
    }

    pub(crate) fn hunks(&self) -> &[PreparedHunk] {
        &self.hunks
    }
}

/// Looks up a matching `Arc<PreparedPatch>` in `runtime.shared_diff_cache()`, falling back to a
/// cached `whole_file: true` patch when requesting a hunk-only (`whole_file: false`) view so
/// Agent and Editor reuse the exact same patch without repeat Git diffs (`#1433`).
pub fn load_or_prepare_patch(
    runtime: &BackendRuntime,
    key: DiffCacheKey,
    fetch: impl FnOnce() -> AppResult<FileDiff>,
) -> AppResult<Arc<PreparedPatch>> {
    let cache = runtime.shared_diff_cache();
    if let Some(hit) = cache.get::<PreparedPatch>(&key) {
        return Ok(hit);
    }
    if !key.whole_file {
        let mut whole_key = key.clone();
        whole_key.whole_file = true;
        if let Some(hit) = cache.get::<PreparedPatch>(&whole_key) {
            return Ok(hit);
        }
    }
    let diff = fetch()?;
    let patch = PreparedPatch::from_file_diff(diff);
    cache.insert(key, Arc::clone(&patch), patch.byte_size());
    Ok(patch)
}

pub(crate) fn is_whole_file_hunks(hunks: &[DiffHunk]) -> bool {
    matches!(hunks, [hunk] if hunk.lines.first().is_some_and(|line| {
        line.old_line.or(line.new_line) == Some(1)
    }))
}

pub(crate) fn prepare_hunks(hunks: &[DiffHunk]) -> (Vec<PreparedHunk>, usize, usize, usize) {
    let mut out = Vec::with_capacity(hunks.len());
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut max_chars = 0usize;

    for hunk in hunks {
        let runs = split_runs(&hunk.lines);
        let mut prepared_lines = Vec::with_capacity(hunk.lines.len());
        for (changed, run) in &runs {
            let slice = &hunk.lines[run.clone()];
            if !changed {
                for line in slice {
                    let chars = capped_char_count(&line.text);
                    max_chars = max_chars.max(chars);
                    prepared_lines.push(plain_prepared_line(line));
                }
                continue;
            }
            let mut idx = 0usize;
            while idx < slice.len() {
                let removed = side_block(&slice[idx..], "removed");
                let added = side_block(&slice[idx + removed.len()..], "added");
                if removed.is_empty() && added.is_empty() {
                    let line = &slice[idx];
                    max_chars = max_chars.max(capped_char_count(&line.text));
                    prepared_lines.push(plain_prepared_line(line));
                    idx += 1;
                    continue;
                }
                for (i, line) in removed.iter().enumerate() {
                    if line.kind == "removed" {
                        deletions += 1;
                    }
                    max_chars = max_chars.max(capped_char_count(&line.text));
                    let peer = added
                        .get(i)
                        .filter(|p| is_changed(line) && is_changed(p))
                        .map(|p| p.text.as_str());
                    prepared_lines.push(paired_prepared_line(line, peer));
                }
                for (i, line) in added.iter().enumerate() {
                    if line.kind == "added" {
                        additions += 1;
                    }
                    max_chars = max_chars.max(capped_char_count(&line.text));
                    let peer = removed
                        .get(i)
                        .filter(|p| is_changed(line) && is_changed(p))
                        .map(|p| p.text.as_str());
                    prepared_lines.push(paired_prepared_line(line, peer));
                }
                idx += removed.len() + added.len();
            }
        }
        out.push(PreparedHunk {
            header: SharedString::from(hunk.header.clone()),
            lines: prepared_lines,
            runs,
        });
    }
    (out, additions, deletions, max_chars)
}

fn side_block<'a>(lines: &'a [DiffLine], kind: &str) -> &'a [DiffLine] {
    let is_other =
        |(idx, line): (usize, &DiffLine)| line.kind != kind && (idx == 0 || line.kind != "meta");
    let end = lines.iter().enumerate().position(is_other);
    &lines[..end.unwrap_or(lines.len())]
}

fn capped_char_count(text: &str) -> usize {
    text.chars().take(MAX_DIFF_RENDER_LINE_CHARS + 1).count()
}

fn plain_prepared_line(line: &DiffLine) -> PreparedLine {
    let kind = DiffLineKind::from_str(&line.kind);
    let raw_text = SharedString::from(line.text.clone());
    let word_spans = Arc::from([(false, raw_text.clone())]);
    PreparedLine {
        kind,
        is_meta: line.kind == "meta",
        old_line: line.old_line,
        new_line: line.new_line,
        raw_text,
        word_spans,
    }
}

fn paired_prepared_line(line: &DiffLine, peer: Option<&str>) -> PreparedLine {
    let kind = DiffLineKind::from_str(&line.kind);
    let raw_text = SharedString::from(line.text.clone());
    let word_spans = if peer.is_some() && kind.is_added().is_some() {
        WORD_DIFF_COMPUTATIONS.fetch_add(1, Ordering::Relaxed);
        Arc::from(compute_word_spans(&line.text, peer, kind.is_added()))
    } else {
        Arc::from([(false, raw_text.clone())])
    };
    PreparedLine {
        kind,
        is_meta: line.kind == "meta",
        old_line: line.old_line,
        new_line: line.new_line,
        raw_text,
        word_spans,
    }
}

/// Computes merged `[start..end)` hunk windows with [`CONTEXT_LINES`] context around every
/// changed run inside a whole-file `PreparedHunk`, for hunk-only Agent projections.
pub(crate) fn whole_file_hunk_windows(hunk: &PreparedHunk) -> Vec<Range<usize>> {
    let len = hunk.lines.len();
    let mut windows: Vec<Range<usize>> = Vec::new();
    for (changed, run) in &hunk.runs {
        if !*changed {
            continue;
        }
        let start = run.start.saturating_sub(CONTEXT_LINES);
        let end = (run.end + CONTEXT_LINES).min(len);
        match windows.last_mut() {
            Some(prev) if start <= prev.end => prev.end = prev.end.max(end),
            _ => windows.push(start..end),
        }
    }
    windows
}

pub(crate) fn synthetic_hunk_header(lines: &[PreparedLine]) -> SharedString {
    let old_start = lines.iter().find_map(|l| l.old_line).unwrap_or(0);
    let old_count = lines.iter().filter(|l| l.old_line.is_some()).count();
    let new_start = lines.iter().find_map(|l| l.new_line).unwrap_or(0);
    let new_count = lines.iter().filter(|l| l.new_line.is_some()).count();
    SharedString::from(format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
    ))
}

fn compute_word_spans(
    text: &str,
    peer: Option<&str>,
    is_add: Option<bool>,
) -> Vec<(bool, SharedString)> {
    let plain = || vec![(false, SharedString::from(text.to_owned()))];
    let is_short = |text: &&str| text.len() <= MAX_WORD_DIFF_BYTES;
    let peer = peer.filter(|peer| is_short(peer) && is_short(&text));
    let (Some(peer_text), Some(added)) = (peer, is_add) else {
        return plain();
    };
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
        return plain();
    }
    spans
        .into_iter()
        .map(|(e, s)| (e, SharedString::from(s)))
        .collect()
}

fn estimate_file_diff_bytes(diff: &FileDiff) -> usize {
    let hunks_bytes: usize = diff
        .hunks
        .iter()
        .map(|h| {
            h.header.len()
                + h.lines
                    .iter()
                    .map(|l| l.kind.len() + l.text.len() + std::mem::size_of::<DiffLine>())
                    .sum::<usize>()
        })
        .sum();
    std::mem::size_of::<FileDiff>()
        + diff.resource.root_id.len()
        + diff.resource.relative_path.len()
        + hunks_bytes
}
