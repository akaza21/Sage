use std::io::Read;

use crate::Workspace;
use sage_domain::resource::ResourceRef;

use super::{
    contained_file::{ContainedFile, open_contained_file},
    engine::{RootCounters, SearchBudget, SearchEngine},
    literal_match::LiteralQuery,
    types::{SearchLimitReason, WorkspaceSearchMatch, push_reason},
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
    Opened { byte_len: u64, body: FileBody },
}

pub(super) enum FileBody {
    /// Over the per-file bound or the bytes still left, so never read.
    NotRead,
    Unreadable,
    Read {
        len: u64,
        text: TextScan,
    },
}

pub(super) enum TextScan {
    Binary,
    NotUtf8,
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
}

impl SearchEngine {
    /// `bytes_left` lets a scan that runs in walk order skip a read the
    /// budget would refuse; a scan run ahead passes `u64::MAX`.
    pub(super) fn scan_file(
        &self,
        workspace: &Workspace,
        relative_path: &str,
        query: ScanQuery<'_>,
        bytes_left: u64,
    ) -> FileScan {
        let resource = workspace.resource_unchecked(relative_path);
        let ContainedFile { file, byte_len } = match open_contained_file(workspace, &resource) {
            Ok(contained) => contained,
            Err(_) => return FileScan::Unopened,
        };
        if byte_len > self.limits.max_file_bytes || byte_len > bytes_left {
            return FileScan::Opened {
                byte_len,
                body: FileBody::NotRead,
            };
        }
        let mut bytes = Vec::with_capacity(byte_len as usize);
        let mut file = file.take(byte_len);
        // The head settles whether a File is binary, so a binary File is not
        // read further. It is still charged its whole length, as when it was.
        let head = (&mut file)
            .take(BINARY_SNIFF_BYTES.min(byte_len))
            .read_to_end(&mut bytes);
        if head.is_ok() && bytes.contains(&0) {
            return FileScan::Opened {
                byte_len,
                body: FileBody::Read {
                    len: byte_len,
                    text: TextScan::Binary,
                },
            };
        }
        if head.is_err() || file.read_to_end(&mut bytes).is_err() {
            return FileScan::Opened {
                byte_len,
                body: FileBody::Unreadable,
            };
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(content) => TextScan::Text(self.collect_matches(resource, content, query)),
            Err(_) => TextScan::NotUtf8,
        };
        FileScan::Opened {
            byte_len,
            body: FileBody::Read {
                len: bytes.len() as u64,
                text,
            },
        }
    }

    pub(super) fn apply_scan(
        &self,
        scan: FileScan,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
        counters: &mut RootCounters,
    ) {
        let (byte_len, body) = match scan {
            FileScan::Unopened => {
                counters.error_count += 1;
                counters.partial = true;
                return;
            }
            FileScan::Opened { byte_len, body } => (byte_len, body),
        };
        if byte_len > self.limits.max_file_bytes {
            counters.skipped_files += 1;
            counters.partial = true;
            push_reason(&mut budget.reasons, SearchLimitReason::FileSize);
            return;
        }
        if budget.bytes_scanned.saturating_add(byte_len) > self.limits.max_total_bytes {
            push_reason(&mut budget.reasons, SearchLimitReason::Bytes);
            counters.partial = true;
            return;
        }
        let (len, text) = match body {
            FileBody::Read { len, text } => (len, text),
            // `NotRead` cannot reach here: both of its causes returned above.
            FileBody::NotRead | FileBody::Unreadable => {
                counters.error_count += 1;
                counters.partial = true;
                return;
            }
        };
        budget.bytes_scanned += len;
        counters.bytes_scanned += len;
        counters.files_scanned += 1;
        match text {
            // Binary files are skipped like symlinks: counted, while the search
            // stays complete. Text that is not UTF-8 was not
            // searched, so it still marks the root partial.
            TextScan::Binary => counters.skipped_files += 1,
            TextScan::NotUtf8 => {
                counters.skipped_files += 1;
                counters.partial = true;
            }
            TextScan::Text(found) => {
                for found in found {
                    matches.push(found);
                    if matches.len() == self.limits.max_results {
                        push_reason(&mut budget.reasons, SearchLimitReason::Results);
                        counters.partial = true;
                        return;
                    }
                }
            }
        }
    }

    fn collect_matches(
        &self,
        resource: ResourceRef,
        content: &str,
        query: ScanQuery<'_>,
    ) -> Vec<WorkspaceSearchMatch> {
        let mut matches = Vec::new();
        if !query.literal.file_may_match(content) {
            return matches;
        }
        for (line_index, raw_line) in content.split('\n').enumerate() {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let mut found = LineMatches::new(line, self.limits.max_preview_chars);
            query
                .literal
                .for_each_match(line, query.whole_word, |(start, _)| {
                    matches.push(found.at(&resource, one_based(line_index), start));
                    matches.len() < self.limits.max_results
                });
            if matches.len() == self.limits.max_results {
                break;
            }
        }
        matches
    }
}

/// Columns count on from the last match and the preview is built once, so a long
/// line costs one pass, not one per match.
pub(super) struct LineMatches<'a> {
    line: &'a str,
    max_preview_chars: usize,
    preview: Option<String>,
    counted_to: usize,
    column: u32,
}

impl<'a> LineMatches<'a> {
    pub(super) fn new(line: &'a str, max_preview_chars: usize) -> Self {
        Self {
            line,
            max_preview_chars,
            preview: None,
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
        start: usize,
    ) -> WorkspaceSearchMatch {
        let column_number = self.column(start);
        let (line, max_chars) = (self.line, self.max_preview_chars);
        let preview = if line.len() <= max_chars {
            self.preview
                .get_or_insert_with(|| bounded_preview_around(line, start, max_chars))
                .clone()
        } else {
            bounded_preview_around(line, start, max_chars)
        };
        WorkspaceSearchMatch {
            resource: resource.clone(),
            line_number,
            column_number,
            preview,
        }
    }
}

fn bounded_preview_around(line: &str, match_byte: usize, max_chars: usize) -> String {
    let trimmed_start = line.trim_start();
    let leading_ws = line.len().saturating_sub(trimmed_start.len());
    let trimmed = trimmed_start.trim_end();
    let total_chars = trimmed.chars().count();
    if total_chars <= max_chars {
        return trimmed.into();
    }
    let rel_byte = match_byte.saturating_sub(leading_ws).min(trimmed.len());
    let mut safe_byte = rel_byte;
    while safe_byte > 0 && !trimmed.is_char_boundary(safe_byte) {
        safe_byte -= 1;
    }
    let match_char = trimmed[..safe_byte].chars().count();
    if match_char.saturating_add(24) < max_chars {
        let mut preview = trimmed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect::<String>();
        preview.push('…');
        return preview;
    }
    let half = max_chars / 2;
    let start_char = match_char
        .saturating_sub(half)
        .min(total_chars.saturating_sub(max_chars.saturating_sub(1)));
    let has_prefix = start_char > 0;
    let budget = max_chars.saturating_sub(usize::from(has_prefix));
    let has_suffix = start_char.saturating_add(budget) < total_chars;
    let body_chars = budget.saturating_sub(usize::from(has_suffix));
    let mut preview = String::with_capacity(max_chars + 6);
    if has_prefix {
        preview.push('…');
    }
    preview.extend(trimmed.chars().skip(start_char).take(body_chars));
    if has_suffix {
        preview.push('…');
    }
    preview
}

pub(super) fn one_based(zero_based: usize) -> u32 {
    u32::try_from(zero_based.saturating_add(1)).unwrap_or(u32::MAX)
}
