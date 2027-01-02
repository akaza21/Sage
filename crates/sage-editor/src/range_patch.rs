//! Bounded, verified range-edit patching for remote and direct editor saves (`#1400`).

use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{BufferSnapshotRequest, DocumentVersion, TextEncoding},
    resource::ResourceRef,
};
use sage_workspace::{MAX_EDITABLE_BYTES, Workspace};

use crate::{
    content::{SaveFormatOptions, fingerprint, validate_line_ending},
    filesystem::read_disk_document_if_present,
    persistence::EditorPersistence,
    projection::{ABSENT_FINGERPRINT, absent_version},
    resource::normalized_resource,
    save_direct::{DirectSaveOutcome, save_direct_checked_with_stat},
};

/// Maximum number of sorted, non-overlapping range edits admitted in one request.
pub const MAX_RANGE_EDITS: usize = 64;
/// Maximum total replacement payload bytes admitted across one range-edit request.
pub const MAX_RANGE_EDIT_PAYLOAD_BYTES: usize = 256 * 1024;

/// One UTF-8 byte range `[start, end)` inside canonical editor text replaced by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRangeEdit {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// One 0-based line range `[start_line, end_line)` inside canonical editor text
/// replaced by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRangeEdit {
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
}

/// Structured fallback reason indicating a range patch could not be safely applied
/// without mutating disk or recovery state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangePatchFallback {
    TooManyEdits {
        count: usize,
        max: usize,
    },
    PayloadTooLarge {
        bytes: usize,
        max: usize,
    },
    InvalidRange {
        index: usize,
        start: u64,
        end: u64,
        base_len: u64,
    },
    OverlappingOrUnsorted {
        index: usize,
        prev_end: u64,
        next_start: u64,
    },
    NotCharBoundary {
        index: usize,
        offset: u64,
    },
    LineOutOfBounds {
        index: usize,
        start_line: u32,
        end_line: u32,
        line_count: usize,
    },
    OutputTooLarge {
        byte_len: u64,
        max: u64,
    },
    ResultLengthMismatch {
        expected: u64,
        actual: u64,
    },
    ResultFingerprintMismatch,
    BaseMismatch,
}

/// Request to save bounded range edits against a verified disk base version.
#[derive(Debug, Clone)]
pub struct RangeSaveRequest {
    pub resource: ResourceRef,
    pub base: DocumentVersion,
    pub line_ending: String,
    pub encoding: TextEncoding,
    pub revision: u64,
    pub format: SaveFormatOptions,
    pub expected_text_fingerprint: String,
    pub expected_text_byte_len: u64,
    pub edits: Vec<TextRangeEdit>,
}

/// Result of applying a verified range save on disk.
#[derive(Debug, Clone)]
pub enum RangeSaveOutcome {
    /// Patch applied and ran through the full atomic direct-save path.
    Saved(Box<DirectSaveOutcome>),
    /// Disk no longer matches `request.base` (or was deleted). Disk and recovery
    /// state are untouched so callers can surface a conflict without data loss.
    BaseConflict {
        disk: DocumentVersion,
        deleted: bool,
    },
    /// Edits failed validation or hash verification against the base. Callers
    /// may safely fall back to a full-snapshot save; disk and recovery are untouched.
    Fallback(RangePatchFallback),
}

/// Returns whether a non-empty edit list is compact enough to send as range edits
/// instead of escalating to a full snapshot save.
pub fn should_use_range_edits(base_byte_len: usize, edits: &[TextRangeEdit]) -> bool {
    if edits.is_empty() || edits.len() > MAX_RANGE_EDITS {
        return false;
    }
    let payload: usize = edits.iter().map(|edit| edit.text.len()).sum();
    payload <= MAX_RANGE_EDIT_PAYLOAD_BYTES && payload <= base_byte_len / 2
}

/// Computes the minimal UTF-8 char-boundary-aligned single range edit turning
/// `base` into `updated`, or `None` when the strings are identical.
pub fn compute_single_range_edit(base: &str, updated: &str) -> Option<TextRangeEdit> {
    if base == updated {
        return None;
    }
    let base_bytes = base.as_bytes();
    let upd_bytes = updated.as_bytes();
    let min_len = base_bytes.len().min(upd_bytes.len());
    let mut prefix = 0usize;
    while prefix < min_len && base_bytes[prefix] == upd_bytes[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!base.is_char_boundary(prefix) || !updated.is_char_boundary(prefix)) {
        prefix -= 1;
    }

    let mut base_end = base_bytes.len();
    let mut upd_end = upd_bytes.len();
    while base_end > prefix
        && upd_end > prefix
        && base_bytes[base_end - 1] == upd_bytes[upd_end - 1]
    {
        base_end -= 1;
        upd_end -= 1;
    }
    while base_end < base.len()
        && upd_end < updated.len()
        && (!base.is_char_boundary(base_end) || !updated.is_char_boundary(upd_end))
    {
        base_end += 1;
        upd_end += 1;
    }

    Some(TextRangeEdit {
        start: prefix as u64,
        end: base_end as u64,
        text: updated[prefix..upd_end].to_owned(),
    })
}

/// Validates sorted, non-overlapping UTF-8 byte ranges against `base_text` and
/// returns the exact output byte length on success.
pub fn validate_range_edits(
    base_text: &str,
    edits: &[TextRangeEdit],
) -> Result<u64, RangePatchFallback> {
    if edits.len() > MAX_RANGE_EDITS {
        return Err(RangePatchFallback::TooManyEdits {
            count: edits.len(),
            max: MAX_RANGE_EDITS,
        });
    }
    let base_len = base_text.len() as u64;
    let mut payload_bytes = 0usize;
    let mut output_len = base_len as i128;
    let mut prev_end = 0u64;

    for (index, edit) in edits.iter().enumerate() {
        payload_bytes = payload_bytes.saturating_add(edit.text.len());
        if payload_bytes > MAX_RANGE_EDIT_PAYLOAD_BYTES {
            return Err(RangePatchFallback::PayloadTooLarge {
                bytes: payload_bytes,
                max: MAX_RANGE_EDIT_PAYLOAD_BYTES,
            });
        }
        if edit.start > edit.end || edit.end > base_len {
            return Err(RangePatchFallback::InvalidRange {
                index,
                start: edit.start,
                end: edit.end,
                base_len,
            });
        }
        if index > 0 && edit.start < prev_end {
            return Err(RangePatchFallback::OverlappingOrUnsorted {
                index,
                prev_end,
                next_start: edit.start,
            });
        }
        let start = edit.start as usize;
        let end = edit.end as usize;
        if !base_text.is_char_boundary(start) {
            return Err(RangePatchFallback::NotCharBoundary {
                index,
                offset: edit.start,
            });
        }
        if !base_text.is_char_boundary(end) {
            return Err(RangePatchFallback::NotCharBoundary {
                index,
                offset: edit.end,
            });
        }
        output_len = output_len - i128::from(edit.end - edit.start) + edit.text.len() as i128;
        if output_len < 0 || output_len as u64 > MAX_EDITABLE_BYTES {
            return Err(RangePatchFallback::OutputTooLarge {
                byte_len: output_len.max(0) as u64,
                max: MAX_EDITABLE_BYTES,
            });
        }
        prev_end = edit.end;
    }

    Ok(output_len as u64)
}

/// Resolves 0-based line ranges `[start_line, end_line)` against `base_text`
/// into validated UTF-8 byte-offset `TextRangeEdit`s.
pub fn resolve_line_range_edits(
    base_text: &str,
    edits: &[LineRangeEdit],
) -> Result<Vec<TextRangeEdit>, RangePatchFallback> {
    if edits.len() > MAX_RANGE_EDITS {
        return Err(RangePatchFallback::TooManyEdits {
            count: edits.len(),
            max: MAX_RANGE_EDITS,
        });
    }
    let mut line_starts = vec![0usize];
    for (idx, byte) in base_text.bytes().enumerate() {
        if byte == b'\n' {
            line_starts.push(idx + 1);
        }
    }
    if !base_text.is_empty() && !base_text.ends_with('\n') {
        line_starts.push(base_text.len());
    }
    let line_count = line_starts.len().saturating_sub(1);

    let mut resolved = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let start_line = edit.start_line as usize;
        let end_line = edit.end_line as usize;
        if start_line > end_line || end_line > line_count {
            return Err(RangePatchFallback::LineOutOfBounds {
                index,
                start_line: edit.start_line,
                end_line: edit.end_line,
                line_count,
            });
        }
        resolved.push(TextRangeEdit {
            start: line_starts[start_line] as u64,
            end: line_starts[end_line] as u64,
            text: edit.text.clone(),
        });
    }
    validate_range_edits(base_text, &resolved)?;
    Ok(resolved)
}

/// Applies validated byte-range edits in a single linear pass.
pub fn apply_range_edits(
    base_text: &str,
    edits: &[TextRangeEdit],
) -> Result<String, RangePatchFallback> {
    let out_len = validate_range_edits(base_text, edits)?;
    Ok(apply_unchecked_linear(base_text, edits, out_len as usize))
}

/// Applies bounded range edits and verifies the patched text matches both
/// `expected_len` and `expected_fingerprint` before returning.
pub fn apply_verified_range_edits(
    base_text: &str,
    edits: &[TextRangeEdit],
    expected_len: u64,
    expected_fingerprint: &str,
) -> Result<String, RangePatchFallback> {
    let out_len = validate_range_edits(base_text, edits)?;
    if out_len != expected_len {
        return Err(RangePatchFallback::ResultLengthMismatch {
            expected: expected_len,
            actual: out_len,
        });
    }
    let patched = apply_unchecked_linear(base_text, edits, out_len as usize);
    if fingerprint(patched.as_bytes()) != expected_fingerprint {
        return Err(RangePatchFallback::ResultFingerprintMismatch);
    }
    Ok(patched)
}

fn apply_unchecked_linear(base_text: &str, edits: &[TextRangeEdit], out_len: usize) -> String {
    let mut out = String::with_capacity(out_len);
    let mut cursor = 0usize;
    for edit in edits {
        let start = edit.start as usize;
        let end = edit.end as usize;
        out.push_str(&base_text[cursor..start]);
        out.push_str(&edit.text);
        cursor = end;
    }
    out.push_str(&base_text[cursor..]);
    out
}

/// Saves bounded range edits directly to disk against a verified base revision.
///
/// Refuses stale bases (`RangeSaveOutcome::BaseConflict`) or malformed/mismatched
/// edits (`RangeSaveOutcome::Fallback`) without altering disk or recovery state.
pub fn save_ranges_direct_with_stat(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: RangeSaveRequest,
) -> AppResult<RangeSaveOutcome> {
    if request.revision == 0 {
        return Err(AppError::InvalidRequest(
            "buffer revision must be greater than zero".into(),
        ));
    }
    validate_line_ending(&request.line_ending)?;
    let resource = normalized_resource(workspace, &request.resource)?;
    if request.base.fingerprint == ABSENT_FINGERPRINT {
        return Ok(RangeSaveOutcome::Fallback(RangePatchFallback::BaseMismatch));
    }
    let Some(disk) = read_disk_document_if_present(workspace, &resource.relative_path)? else {
        return Ok(RangeSaveOutcome::BaseConflict {
            disk: absent_version(),
            deleted: true,
        });
    };
    if disk.version.fingerprint != request.base.fingerprint
        || disk.version.byte_len != request.base.byte_len
    {
        return Ok(RangeSaveOutcome::BaseConflict {
            disk: disk.version,
            deleted: false,
        });
    }
    let patched = match apply_verified_range_edits(
        &disk.canonical_content,
        &request.edits,
        request.expected_text_byte_len,
        &request.expected_text_fingerprint,
    ) {
        Ok(patched) => patched,
        Err(reason) => return Ok(RangeSaveOutcome::Fallback(reason)),
    };
    let snapshot = BufferSnapshotRequest {
        resource,
        base: request.base,
        line_ending: request.line_ending,
        encoding: request.encoding,
        content: patched,
        revision: request.revision,
    };
    let saved = save_direct_checked_with_stat(store, workspace, snapshot, request.format)?;
    Ok(RangeSaveOutcome::Saved(Box::new(saved)))
}
