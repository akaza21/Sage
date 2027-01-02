//! Cooperative, chunked file scanning with per-worker `ScanScratch` reuse
//! and zero-clone slice decoding (`#1407`).

use std::io::Read;

use crate::{
    Workspace, content_fingerprint, decode_text_slice, text_encoding::is_utf16, without_bom,
};
use sage_domain::resource::ResourceRef;

use super::{
    contained_dir::ContainedDir,
    contained_file::{ContainedFile, open_contained_file},
    engine::{SearchBudget, SearchEngine},
    literal_match::LiteralQuery,
    preview::{LineMatches, one_based},
    types::{SearchLimitReason, WorkspaceSearchMatch},
};

/// A NUL byte within this leading window marks a File as binary, matching Git.
pub(super) const BINARY_SNIFF_BYTES: u64 = 8_192;
const READ_CHUNK_BYTES: usize = 64 * 1024;
const MAX_RETAINED_SCRATCH_BYTES: usize = 256 * 1024;
const MATCH_CANCEL_CHECK_LINES: usize = 256;

/// Reusable per-worker byte buffer bounded to `MAX_RETAINED_SCRATCH_BYTES`
/// between files so parallel workers avoid per-file allocations and never
/// permanently retain multi-megabyte buffers.
pub(super) struct ScanScratch {
    bytes: Vec<u8>,
}

impl ScanScratch {
    pub(super) fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn reset(&mut self) {
        self.bytes.clear();
        if self.bytes.capacity() > MAX_RETAINED_SCRATCH_BYTES {
            self.bytes = Vec::with_capacity(MAX_RETAINED_SCRATCH_BYTES);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ScanQuery<'a> {
    pub(super) literal: &'a LiteralQuery,
    pub(super) whole_word: bool,
}

/// Depends on nothing but the File, so it can run ahead on another thread;
/// `apply_scan` then charges it to the budget in walk order.
pub(super) enum FileScan {
    Cancelled,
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
    #[expect(
        clippy::too_many_arguments,
        reason = "scan_file threads worker scratch buffer alongside dir handle, path, query, and byte budget"
    )]
    pub(super) fn scan_file(
        &self,
        workspace: &Workspace,
        dir: Option<&ContainedDir>,
        relative_path: &str,
        name: &str,
        query: ScanQuery<'_>,
        bytes_left: u64,
        scratch: &mut ScanScratch,
    ) -> FileScan {
        if self.control.is_cancelled() {
            return FileScan::Cancelled;
        }
        let resource = workspace.resource_unchecked(relative_path);
        let contained = match dir {
            Some(dir) => dir.open_file(name),
            None => open_contained_file(workspace, &resource),
        };
        let ContainedFile { file, byte_len } = match contained {
            Ok(contained) => contained,
            Err(_) => return FileScan::Unopened,
        };
        self.control.note_file_opened();
        if byte_len > self.limits.max_file_bytes {
            return FileScan::Opened(FileBody::NotReadTooLarge);
        }
        if byte_len > bytes_left {
            return FileScan::Opened(FileBody::NotReadBudget);
        }
        if self.control.is_cancelled() {
            return FileScan::Cancelled;
        }

        let sniff_cap = BINARY_SNIFF_BYTES.min(byte_len) as usize;
        let mut head_buf = [0_u8; BINARY_SNIFF_BYTES as usize];
        let mut head_len = 0_usize;
        let mut file = file.take(byte_len);
        while head_len < sniff_cap {
            if self.control.is_cancelled() {
                return FileScan::Cancelled;
            }
            match file.read(&mut head_buf[head_len..sniff_cap]) {
                Ok(0) => break,
                Ok(n) => {
                    head_len += n;
                    self.control.note_bytes_read(n as u64);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return FileScan::Opened(FileBody::Unreadable),
            }
        }
        // Sniff the head before growing `scratch`, and never charge binary
        // files against the text search budget.
        let head = &head_buf[..head_len];
        if head.contains(&0) && !is_utf16(head) {
            return FileScan::Opened(FileBody::Read {
                len: 0,
                text: TextScan::Binary,
            });
        }

        scratch.reset();
        scratch.bytes.extend_from_slice(head);
        while (scratch.bytes.len() as u64) < byte_len {
            if self.control.is_cancelled() {
                scratch.reset();
                return FileScan::Cancelled;
            }
            let remaining = (byte_len - scratch.bytes.len() as u64) as usize;
            let want = remaining.min(READ_CHUNK_BYTES);
            let start = scratch.bytes.len();
            scratch.bytes.resize(start + want, 0);
            match file.read(&mut scratch.bytes[start..start + want]) {
                Ok(0) => {
                    scratch.bytes.truncate(start);
                    break;
                }
                Ok(n) => {
                    scratch.bytes.truncate(start + n);
                    self.control.note_bytes_read(n as u64);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                    scratch.bytes.truncate(start);
                }
                Err(_) => {
                    scratch.reset();
                    return FileScan::Opened(FileBody::Unreadable);
                }
            }
        }
        if self.control.is_cancelled() {
            scratch.reset();
            return FileScan::Cancelled;
        }

        let bytes = &scratch.bytes;
        let text = match std::str::from_utf8(bytes) {
            Ok(content) => match self.collect_matches(resource, content, bytes, query) {
                Some(found) => TextScan::Text(found),
                None => {
                    scratch.reset();
                    return FileScan::Cancelled;
                }
            },
            Err(_) => match decode_text_slice(bytes) {
                Ok((content, _)) => match self.collect_matches(resource, &content, bytes, query) {
                    Some(found) => TextScan::Text(found),
                    None => {
                        scratch.reset();
                        return FileScan::Cancelled;
                    }
                },
                Err(_) if is_utf16(bytes) => TextScan::Binary,
                Err(_) => TextScan::NotDecoded,
            },
        };
        let len = bytes.len() as u64;
        scratch.reset();
        FileScan::Opened(FileBody::Read { len, text })
    }

    pub(super) fn apply_scan(
        &self,
        scan: FileScan,
        matches: &mut Vec<WorkspaceSearchMatch>,
        budget: &mut SearchBudget,
    ) {
        let body = match scan {
            FileScan::Cancelled => {
                budget.truncated = true;
                return;
            }
            FileScan::Unopened => {
                budget.truncated = true;
                return;
            }
            FileScan::Opened(body) => body,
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
    ) -> Option<Vec<WorkspaceSearchMatch>> {
        let mut matches = Vec::new();
        let body = without_bom(content);
        if !query.literal.file_may_match(body) {
            return Some(matches);
        }
        for (line_index, raw_line) in body.split('\n').enumerate() {
            if line_index % MATCH_CANCEL_CHECK_LINES == 0 && self.control.is_cancelled() {
                return None;
            }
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
        if self.control.is_cancelled() {
            return None;
        }
        stamp_fingerprint(&mut matches, bytes);
        Some(matches)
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
