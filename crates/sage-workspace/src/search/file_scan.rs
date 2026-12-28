use std::{io::Read, ops::Range};

use crate::{Workspace, content_fingerprint, decode_text, text_encoding::is_utf16, without_bom};
use sage_domain::resource::ResourceRef;

use super::{
    contained_dir::ContainedDir,
    contained_file::{ContainedFile, open_contained_file},
    engine::{SearchBudget, SearchEngine},
    literal_match::LiteralQuery,
    types::{SearchLimitReason, WorkspaceSearchMatch},
};

/// A NUL byte within this leading window marks a File as binary, matching Git.
pub(super) const BINARY_SNIFF_BYTES: u64 = 8_192;

#[derive(Clone, Copy)]
pub(super) struct ScanQuery<'a> {
    pub(super) literal: &'a LiteralQuery,
    pub(super) whole_word: bool,
}

/// Depends on nothing but the File, so it can run ahead on another thread;
/// `apply_scan` then charges it to the budget in walk order.
pub(super) enum FileScan {
    Unopened,
    Opened(FileBody),
}

pub(super) enum FileBody {
    /// Over the per-file bound, so never read.
    NotReadTooLarge,
    /// Over the remaining total-bytes budget, so never read.
    NotReadBudget,
    Unreadable,
    Read {
        len: u64,
        text: TextScan,
    },
}

pub(super) enum TextScan {
    Binary,
    NotDecoded,
    Text(Vec<WorkspaceSearchMatch>),
}

impl FileBody {
    pub(super) fn match_count(&self) -> usize {
        match self {
            Self::Read {
                text: TextScan::Text(found),
                ..
            } => found.len(),
            _ => 0,
        }
    }

    pub(super) fn charged_bytes(&self) -> u64 {
        match self {
            Self::Read {
                len,
                text: TextScan::Text(_) | TextScan::NotDecoded,
            } => *len,
            _ => 0,
        }
    }
}

impl SearchEngine {
    /// `bytes_left` lets a scan that runs in walk order skip a read the
    /// budget would refuse; a scan run ahead passes `u64::MAX`.
    pub(super) fn scan_file(
        &self,
        workspace: &Workspace,
        dir: Option<&ContainedDir>,
        relative_path: &str,
        name: &str,
        query: ScanQuery<'_>,
        bytes_left: u64,
    ) -> FileScan {
        let resource = workspace.resource_unchecked(relative_path);
        let contained = match dir {
            Some(dir) => dir.open_file(name),
            None => open_contained_file(workspace, &resource),
        };
        let ContainedFile { file, byte_len } = match contained {
            Ok(contained) => contained,
            Err(_) => return FileScan::Unopened,
        };
        if byte_len > self.limits.max_file_bytes {
            return FileScan::Opened(FileBody::NotReadTooLarge);
        }
        if byte_len > bytes_left {
            return FileScan::Opened(FileBody::NotReadBudget);
        }
        let sniff_cap = BINARY_SNIFF_BYTES.min(byte_len) as usize;
        let mut head_buf = [0_u8; BINARY_SNIFF_BYTES as usize];
        let mut head_len = 0_usize;
        let mut file = file.take(byte_len);
        while head_len < sniff_cap {
            match file.read(&mut head_buf[head_len..sniff_cap]) {
                Ok(0) => break,
                Ok(n) => head_len += n,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return FileScan::Opened(FileBody::Unreadable),
            }
        }
        // Sniff the head before allocating `Vec::with_capacity(byte_len)`, and
        // never charge binary files against the text search budget.
        let head = &head_buf[..head_len];
        if head.contains(&0) && !is_utf16(head) {
            return FileScan::Opened(FileBody::Read {
                len: 0,
                text: TextScan::Binary,
            });
        }
        let mut bytes = Vec::with_capacity(byte_len as usize);
        bytes.extend_from_slice(&head_buf[..head_len]);
        if (head_len as u64) < byte_len && file.read_to_end(&mut bytes).is_err() {
            return FileScan::Opened(FileBody::Unreadable);
        }
        let matches_in =
            |content: &str| TextScan::Text(self.collect_matches(resource, content, &bytes, query));
        let text = match std::str::from_utf8(&bytes) {
            Ok(content) => matches_in(content),
            Err(_) => match decode_text(bytes.clone()) {
                Ok((content, _)) => matches_in(&content),
                Err(_) if is_utf16(&bytes) => TextScan::Binary,
                Err(_) => TextScan::NotDecoded,
            },
        };
        FileScan::Opened(FileBody::Read {
            len: bytes.len() as u64,
            text,
        })
    }

    pub(super) fn apply_scan(
        &self,
        scan: FileScan,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
    ) {
        let FileScan::Opened(body) = scan else {
            budget.truncated = true;
            return;
        };
        let (len, text) = match body {
            FileBody::Read { len, text } => (len, text),
            FileBody::NotReadTooLarge => {
                budget.record_limit(SearchLimitReason::FileSize);
                return;
            }
            FileBody::NotReadBudget => {
                budget.record_limit(SearchLimitReason::Bytes);
                return;
            }
            FileBody::Unreadable => {
                budget.truncated = true;
                return;
            }
        };
        if matches!(text, TextScan::Binary) {
            return;
        }
        if budget.bytes_scanned.saturating_add(len) > self.limits.max_total_bytes {
            budget.record_limit(SearchLimitReason::Bytes);
            return;
        }
        budget.bytes_scanned += len;
        match text {
            TextScan::Binary => {}
            TextScan::NotDecoded => budget.truncated = true,
            TextScan::Text(found) => {
                let room = self.limits.max_results - matches.len();
                matches.extend(found.into_iter().take(room));
                if matches.len() == self.limits.max_results {
                    budget.record_limit(SearchLimitReason::Results);
                }
            }
        }
    }

    fn collect_matches(
        &self,
        resource: ResourceRef,
        content: &str,
        bytes: &[u8],
        query: ScanQuery<'_>,
    ) -> Vec<WorkspaceSearchMatch> {
        let mut matches = Vec::new();
        let body = without_bom(content);
        if !query.literal.file_may_match(body) {
            return matches;
        }
        for (line_index, raw_line) in body.split('\n').enumerate() {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let mut found = LineMatches::new(line, self.limits.max_preview_chars);
            query
                .literal
                .for_each_match(line, query.whole_word, |(start, end)| {
                    matches.push(found.at(&resource, one_based(line_index), start..end));
                    matches.len() < self.limits.max_results
                });
            if matches.len() == self.limits.max_results {
                break;
            }
        }
        stamp_fingerprint(&mut matches, bytes);
        matches
    }
}

fn stamp_fingerprint(matches: &mut [WorkspaceSearchMatch], bytes: &[u8]) {
    if matches.is_empty() {
        return;
    }
    let fingerprint = content_fingerprint(bytes);
    for found in matches {
        found.fingerprint.clone_from(&fingerprint);
    }
}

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
