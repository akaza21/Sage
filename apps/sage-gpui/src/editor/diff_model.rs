//! Precomputed, render-ready diff rows with one-time word-level emphasis (`similar::TextDiff`).
//!
//! Shared by Editor `DiffTabView`, the Agent right-pane Changes diff, and Artifact draft diffs
//! so `render()` performs zero `TextDiff` allocations and virtualizes visible rows.

use gpui::SharedString;
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use similar::{ChangeTag, TextDiff};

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
    Unified {
        row_key: usize,
        line_no: u32,
        old_line: Option<u32>,
        new_line: Option<u32>,
        kind: DiffLineKind,
        spans: Vec<(bool, SharedString)>,
        raw_text: SharedString,
    },
    Split {
        row_key: usize,
        line_no: u32,
        left: Option<PreparedSplitCell>,
        right: Option<PreparedSplitCell>,
    },
}

#[derive(Debug, Clone)]
pub struct PreparedDiff {
    pub rows: Vec<PreparedDiffRow>,
    pub split: bool,
    pub max_chars: usize,
    pub additions: usize,
    pub deletions: usize,
}

impl PreparedDiff {
    pub fn build(diff: &FileDiff, split_mode: bool, max_lines: usize) -> Self {
        Self::build_hunks(&diff.hunks, diff.truncated, split_mode, max_lines)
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
        Self::build_hunks(std::slice::from_ref(&hunk), false, false, max_lines)
    }

    fn build_hunks(
        hunks: &[DiffHunk],
        truncated: bool,
        split_mode: bool,
        max_lines: usize,
    ) -> Self {
        let (additions, deletions) = count_hunk_stats(hunks);
        let mut rows = Vec::new();
        let mut max_chars = 0usize;
        if truncated {
            rows.push(PreparedDiffRow::Banner {
                message: SharedString::from("Diff output was truncated at the safety limit."),
            });
        }
        let mut k = 0usize;
        let mut hit_cap = false;
        for hunk in hunks {
            if k >= max_lines {
                hit_cap = true;
                break;
            }
            rows.push(PreparedDiffRow::HunkHeader {
                header: SharedString::from(hunk.header.clone()),
            });
            if split_mode {
                for (left, right) in build_split_pairs(&hunk.lines) {
                    if k >= max_lines {
                        hit_cap = true;
                        break;
                    }
                    let line_no = right
                        .and_then(|l| l.new_line)
                        .or_else(|| left.and_then(|l| l.old_line))
                        .unwrap_or(1);
                    let left_peer = right.filter(|r| r.kind == "added").map(|r| r.text.as_str());
                    let right_peer = left
                        .filter(|l| l.kind == "removed")
                        .map(|l| l.text.as_str());
                    let left_cell = left.map(|l| {
                        max_chars = max_chars.max(l.text.chars().count());
                        let kind = DiffLineKind::from_str(&l.kind);
                        let is_add = (kind == DiffLineKind::Removed).then_some(false);
                        PreparedSplitCell {
                            line_no: l.old_line,
                            kind,
                            spans: compute_word_spans(&l.text, left_peer, is_add),
                            raw_text: SharedString::from(l.text.clone()),
                        }
                    });
                    let right_cell = right.map(|r| {
                        max_chars = max_chars.max(r.text.chars().count());
                        let kind = DiffLineKind::from_str(&r.kind);
                        let is_add = (kind == DiffLineKind::Added).then_some(true);
                        PreparedSplitCell {
                            line_no: r.new_line,
                            kind,
                            spans: compute_word_spans(&r.text, right_peer, is_add),
                            raw_text: SharedString::from(r.text.clone()),
                        }
                    });
                    rows.push(PreparedDiffRow::Split {
                        row_key: k,
                        line_no,
                        left: left_cell,
                        right: right_cell,
                    });
                    k += 1;
                }
            } else {
                for (line, peer) in build_unified_pairs(&hunk.lines) {
                    if k >= max_lines {
                        hit_cap = true;
                        break;
                    }
                    max_chars = max_chars.max(line.text.chars().count());
                    let kind = DiffLineKind::from_str(&line.kind);
                    let is_add = match kind {
                        DiffLineKind::Added => Some(true),
                        DiffLineKind::Removed => Some(false),
                        DiffLineKind::Context => None,
                    };
                    let line_no = line.new_line.or(line.old_line).unwrap_or(1);
                    rows.push(PreparedDiffRow::Unified {
                        row_key: k,
                        line_no,
                        old_line: line.old_line,
                        new_line: line.new_line,
                        kind,
                        spans: compute_word_spans(
                            &line.text,
                            peer.map(|p| p.text.as_str()),
                            is_add,
                        ),
                        raw_text: SharedString::from(line.text.clone()),
                    });
                    k += 1;
                }
            }
        }
        if hit_cap {
            rows.push(PreparedDiffRow::Banner {
                message: SharedString::from(format!(
                    "Showing first {max_lines} diff lines (display cap reached)."
                )),
            });
        }
        Self {
            rows,
            split: split_mode,
            max_chars,
            additions,
            deletions,
        }
    }

    pub fn row_raw_text(&self, idx: usize) -> Option<String> {
        match self.rows.get(idx)? {
            PreparedDiffRow::Unified { raw_text, .. } => Some(raw_text.to_string()),
            PreparedDiffRow::Split { left, right, .. } => right
                .as_ref()
                .or(left.as_ref())
                .map(|c| c.raw_text.to_string()),
            PreparedDiffRow::HunkHeader { header } => Some(header.to_string()),
            PreparedDiffRow::Banner { .. } => None,
        }
    }

    /// Maps a virtualized list index to either an underlying row index or an injected inline comment.
    pub fn virtual_len(&self, comment_line: Option<(usize, u32)>) -> usize {
        self.rows.len() + usize::from(self.comment_anchor_index(comment_line).is_some())
    }

    pub fn comment_anchor_index(&self, comment_line: Option<(usize, u32)>) -> Option<usize> {
        let (target_key, target_ln) = comment_line?;
        self.rows.iter().position(|r| match r {
            PreparedDiffRow::Unified {
                row_key, line_no, ..
            }
            | PreparedDiffRow::Split {
                row_key, line_no, ..
            } => *row_key == target_key && *line_no == target_ln,
            _ => false,
        })
    }
}

impl PreparedDiffRow {
    /// `(side, 1-based line)` a line comment on this unified row targets: removed lines anchor
    /// to the old side, every other line to the new side.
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
            _ => None,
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

fn build_split_pairs(lines: &[DiffLine]) -> Vec<(Option<&DiffLine>, Option<&DiffLine>)> {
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

fn build_unified_pairs(lines: &[DiffLine]) -> Vec<(&DiffLine, Option<&DiffLine>)> {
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
