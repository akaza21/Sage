//! Bounded line-preview formatting split from `search/file_scan.rs`.

use std::ops::Range;

use sage_domain::resource::ResourceRef;

use super::types::WorkspaceSearchMatch;

/// Columns count on from the last match, so a long line costs one pass, not one
/// per match.
pub(super) struct LineMatches<'a> {
    line: &'a str,
    max_preview_chars: usize,
    counted_to: usize,
    column: u32,
}

impl<'a> LineMatches<'a> {
    pub(super) fn new(line: &'a str, max_preview_chars: usize) -> Self {
        Self {
            line,
            max_preview_chars,
            counted_to: 0,
            column: 1,
        }
    }

    /// The 1-based column of the match at byte `start`, which must not be
    /// before the last one asked for.
    pub(super) fn column(&mut self, start: usize) -> u32 {
        let characters = self.line[self.counted_to..start].chars().count();
        self.column = self
            .column
            .saturating_add(u32::try_from(characters).unwrap_or(u32::MAX));
        self.counted_to = start;
        self.column
    }

    pub(super) fn at(
        &mut self,
        resource: &ResourceRef,
        line_number: u32,
        found: Range<usize>,
    ) -> WorkspaceSearchMatch {
        let column_number = self.column(found.start);
        let (preview, preview_match) =
            bounded_preview_around(self.line, found, self.max_preview_chars);
        WorkspaceSearchMatch {
            resource: resource.clone(),
            line_number,
            column_number,
            preview,
            preview_match,
            fingerprint: String::new(),
        }
    }
}

fn bounded_preview_around(
    line: &str,
    found: Range<usize>,
    max_chars: usize,
) -> (String, Range<usize>) {
    let from = (line.len() - line.trim_start().len()).min(found.start);
    let to = line.trim_end().len().max(found.end);
    let shown = &line[from..to];
    let found = found.start - from..found.end - from;
    if shown.len() <= max_chars {
        return (shown.into(), found);
    }
    let window_bytes = 4 * max_chars;
    let has_more_before = found.start > window_bytes;
    let has_more_after = shown.len().saturating_sub(found.start) > window_bytes;
    let win_start = if has_more_before {
        ceil_char_boundary(shown, found.start - window_bytes)
    } else {
        0
    };
    let win_end = if has_more_after {
        floor_char_boundary(shown, found.start + window_bytes)
    } else {
        shown.len()
    };
    let win = &shown[win_start..win_end];
    let win_chars = win.chars().count();
    if !has_more_before && !has_more_after && win_chars <= max_chars {
        return (win.into(), found);
    }
    let match_char = win[..found.start - win_start].chars().count();
    let start_char = if !has_more_before && match_char.saturating_add(24) < max_chars {
        0
    } else {
        match_char
            .saturating_sub(max_chars / 2)
            .min(win_chars.saturating_sub(max_chars.saturating_sub(1)))
    };
    let prefix = if has_more_before || start_char > 0 {
        "…"
    } else {
        ""
    };
    let budget = max_chars.saturating_sub(prefix.chars().count());
    let suffix = if has_more_after || start_char.saturating_add(budget) < win_chars {
        "…"
    } else {
        ""
    };
    let body_start_in_win = byte_of_char(win, start_char);
    let body = &win[body_start_in_win..];
    let body = &body[..byte_of_char(body, budget.saturating_sub(suffix.chars().count()))];
    let body_start = win_start + body_start_in_win;
    let in_preview = |byte: usize| prefix.len() + byte.saturating_sub(body_start).min(body.len());
    (
        format!("{prefix}{body}{suffix}"),
        in_preview(found.start)..in_preview(found.end),
    )
}

fn ceil_char_boundary(text: &str, index: usize) -> usize {
    (index.min(text.len())..=text.len())
        .find(|&candidate| text.is_char_boundary(candidate))
        .unwrap_or(text.len())
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    (0..=index.min(text.len()))
        .rfind(|&candidate| text.is_char_boundary(candidate))
        .unwrap_or(0)
}

fn byte_of_char(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

pub(super) fn one_based(zero_based: usize) -> u32 {
    u32::try_from(zero_based.saturating_add(1)).unwrap_or(u32::MAX)
}
