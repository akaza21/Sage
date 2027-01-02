//! Bounded off-UI-thread document snapshot capture (`#1403`) and incremental base-relative
//! range edit tracking (`#1400`) for `CodeDocument`, save/recovery, and LSP sync.

use std::ops::Range;
use std::sync::Arc;

use gpui::SharedString;
use gpui_component::Rope;
use sage_editor::{
    MAX_RANGE_EDIT_PAYLOAD_BYTES, MAX_RANGE_EDITS, TextRangeEdit as EditorRangeEdit,
    compute_single_range_edit, should_use_range_edits, validate_range_edits,
};
use sage_host_protocol::rpc::TextRangeEdit as WireRangeEdit;
use sage_workspace::content_fingerprint;

pub use sage_editor::{CapturedRevision, RevisionSnapshotSlot};

use sage_gpui_core::runtime::RangeSaveSubmission;

pub type CapturedDocumentRevision = CapturedRevision<Rope>;

/// Captures an immutable `Rope` revision in O(1) on the UI thread without flattening text.
pub fn capture_rope_revision(
    slot: &RevisionSnapshotSlot,
    revision: u64,
    rope: &Rope,
) -> CapturedDocumentRevision {
    slot.capture(revision, rope.clone())
}

/// Flattens a `Rope` into a pre-sized `String` in one linear pass (call off the UI thread).
pub fn rope_to_string(rope: &Rope) -> String {
    let mut out = String::with_capacity(rope.len());
    for chunk in rope.chunks() {
        out.push_str(chunk);
    }
    out
}

/// Materializes `captured` off the UI thread, reusing a single `Arc<str>` across concurrent
/// save, autosave, unsaved-recovery, and LSP consumers of the same revision.
pub fn materialize_rope_snapshot(captured: &CapturedDocumentRevision) -> Arc<str> {
    captured.materialize_with(rope_to_string)
}

/// Materializes `captured` off the UI thread into a zero-copy `SharedString`.
pub fn materialize_shared_string(captured: &CapturedDocumentRevision) -> SharedString {
    SharedString::from(materialize_rope_snapshot(captured))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BaseEdit {
    base_start: usize,
    base_end: usize,
    text: String,
}

/// Bounded tracker of sorted, non-overlapping byte replacements relative to the last clean
/// base document (`#1400`). Overflows safely so callers fall back cleanly to single-hunk
/// diffing or full-snapshot saves.
#[derive(Debug, Clone, Default)]
pub struct TrackedBaseEdits {
    edits: Vec<BaseEdit>,
    payload_bytes: usize,
    overflowed: bool,
}

impl TrackedBaseEdits {
    pub fn reset(&mut self) {
        self.edits.clear();
        self.payload_bytes = 0;
        self.overflowed = false;
    }

    pub fn mark_overflow(&mut self) {
        self.edits.clear();
        self.payload_bytes = 0;
        self.overflowed = true;
    }

    pub fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    pub fn len(&self) -> usize {
        self.edits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn estimated_bytes(&self) -> usize {
        self.payload_bytes + self.edits.len() * std::mem::size_of::<BaseEdit>()
    }

    /// Composes an edit replacing `doc_range` in current-document byte coordinates with
    /// `inserted` onto the base-relative edit list in O(K) (`K <= MAX_RANGE_EDITS`).
    pub fn record_edit(&mut self, doc_range: Range<usize>, inserted: &str) {
        enum MergeState {
            Pending,
            Open {
                base_start: usize,
                base_end: usize,
                text: String,
                closed_in_edit: bool,
            },
            Emitted,
        }

        if self.overflowed || (doc_range.is_empty() && inserted.is_empty()) {
            return;
        }
        if doc_range.start > doc_range.end || inserted.len() > MAX_RANGE_EDIT_PAYLOAD_BYTES {
            self.mark_overflow();
            return;
        }

        let old_edits = std::mem::take(&mut self.edits);
        let mut next = Vec::with_capacity(old_edits.len() + 1);
        let mut cur_doc = 0usize;
        let mut cur_base = 0usize;
        let mut state = MergeState::Pending;

        for edit in old_edits {
            let edit_base_end = edit.base_end;
            let Some(gap) = edit.base_start.checked_sub(cur_base) else {
                self.mark_overflow();
                return;
            };
            let edit_doc_start = cur_doc + gap;
            let edit_doc_end = edit_doc_start + edit.text.len();

            if edit_doc_end < doc_range.start {
                next.push(edit);
            } else if edit_doc_start > doc_range.end {
                match std::mem::replace(&mut state, MergeState::Emitted) {
                    MergeState::Pending => {
                        let (Some(start_off), Some(end_off)) = (
                            doc_range.start.checked_sub(cur_doc),
                            doc_range.end.checked_sub(cur_doc),
                        ) else {
                            self.mark_overflow();
                            return;
                        };
                        next.push(BaseEdit {
                            base_start: cur_base + start_off,
                            base_end: cur_base + end_off,
                            text: inserted.to_owned(),
                        });
                    }
                    MergeState::Open {
                        base_start,
                        base_end,
                        text,
                        closed_in_edit,
                    } => {
                        let final_end = if closed_in_edit {
                            base_end
                        } else {
                            let Some(end_off) = doc_range.end.checked_sub(cur_doc) else {
                                self.mark_overflow();
                                return;
                            };
                            cur_base + end_off
                        };
                        next.push(BaseEdit {
                            base_start,
                            base_end: final_end,
                            text,
                        });
                    }
                    MergeState::Emitted => {}
                }
                next.push(edit);
            } else {
                let (base_start, mut text) = match state {
                    MergeState::Open {
                        base_start, text, ..
                    } => (base_start, text),
                    MergeState::Pending => {
                        let (b_start, prefix) = if doc_range.start >= edit_doc_start {
                            let cut = doc_range.start - edit_doc_start;
                            if !edit.text.is_char_boundary(cut) {
                                self.mark_overflow();
                                return;
                            }
                            (edit.base_start, &edit.text[..cut])
                        } else {
                            let Some(start_off) = doc_range.start.checked_sub(cur_doc) else {
                                self.mark_overflow();
                                return;
                            };
                            (cur_base + start_off, "")
                        };
                        let mut acc = String::with_capacity(prefix.len() + inserted.len());
                        acc.push_str(prefix);
                        acc.push_str(inserted);
                        (b_start, acc)
                    }
                    MergeState::Emitted => {
                        self.mark_overflow();
                        return;
                    }
                };
                let closed_in_edit = doc_range.end <= edit_doc_end;
                if closed_in_edit {
                    let cut = doc_range.end - edit_doc_start;
                    if !edit.text.is_char_boundary(cut) {
                        self.mark_overflow();
                        return;
                    }
                    text.push_str(&edit.text[cut..]);
                }
                state = MergeState::Open {
                    base_start,
                    base_end: edit_base_end,
                    text,
                    closed_in_edit,
                };
            }

            cur_base = edit_base_end;
            cur_doc = edit_doc_end;
        }

        match state {
            MergeState::Pending => {
                let (Some(start_off), Some(end_off)) = (
                    doc_range.start.checked_sub(cur_doc),
                    doc_range.end.checked_sub(cur_doc),
                ) else {
                    self.mark_overflow();
                    return;
                };
                next.push(BaseEdit {
                    base_start: cur_base + start_off,
                    base_end: cur_base + end_off,
                    text: inserted.to_owned(),
                });
            }
            MergeState::Open {
                base_start,
                base_end,
                text,
                closed_in_edit,
            } => {
                let final_end = if closed_in_edit {
                    base_end
                } else {
                    let Some(end_off) = doc_range.end.checked_sub(cur_doc) else {
                        self.mark_overflow();
                        return;
                    };
                    cur_base + end_off
                };
                next.push(BaseEdit {
                    base_start,
                    base_end: final_end,
                    text,
                });
            }
            MergeState::Emitted => {}
        }

        let payload_bytes: usize = next.iter().map(|e| e.text.len()).sum();
        if next.len() > MAX_RANGE_EDITS || payload_bytes > MAX_RANGE_EDIT_PAYLOAD_BYTES {
            self.mark_overflow();
            return;
        }
        self.edits = next;
        self.payload_bytes = payload_bytes;
    }

    /// Builds a verified `RangeSaveSubmission` off the UI thread when the changes relative to
    /// `base_content` are bounded and eligible for `#1400` `EditorSaveRanges`.
    pub fn build_submission(
        &self,
        base_content: &str,
        updated_content: &str,
    ) -> Option<RangeSaveSubmission> {
        if base_content == updated_content {
            return None;
        }
        let tracked = (!self.overflowed && !self.edits.is_empty()).then(|| {
            self.edits
                .iter()
                .filter(|edit| {
                    base_content
                        .get(edit.base_start..edit.base_end)
                        .is_none_or(|orig| orig != edit.text)
                })
                .map(|edit| EditorRangeEdit {
                    start: edit.base_start as u64,
                    end: edit.base_end as u64,
                    text: edit.text.clone(),
                })
                .collect::<Vec<_>>()
        });

        let candidate = tracked
            .filter(|edits| verified_edits_match(base_content, edits, updated_content))
            .or_else(|| {
                compute_single_range_edit(base_content, updated_content)
                    .map(|edit| vec![edit])
                    .filter(|edits| verified_edits_match(base_content, edits, updated_content))
            })?;

        let wire_edits = candidate
            .into_iter()
            .map(|edit| WireRangeEdit {
                start: edit.start,
                end: edit.end,
                text: edit.text,
            })
            .collect();
        Some(RangeSaveSubmission {
            expected_text_fingerprint: content_fingerprint(updated_content.as_bytes()),
            expected_text_byte_len: updated_content.len() as u64,
            edits: wire_edits,
        })
    }
}

/// Zero-allocation streaming verification that applying `edits` to `base` yields `updated`
/// identically and satisfies `should_use_range_edits` + `validate_range_edits`.
fn verified_edits_match(base: &str, edits: &[EditorRangeEdit], updated: &str) -> bool {
    if !should_use_range_edits(base.len(), edits) {
        return false;
    }
    if validate_range_edits(base, edits) != Ok(updated.len() as u64) {
        return false;
    }
    let mut base_pos = 0usize;
    let mut upd_pos = 0usize;
    for edit in edits {
        let start = edit.start as usize;
        let end = edit.end as usize;
        let prefix = &base[base_pos..start];
        if updated.as_bytes().get(upd_pos..upd_pos + prefix.len()) != Some(prefix.as_bytes()) {
            return false;
        }
        upd_pos += prefix.len();
        if updated.as_bytes().get(upd_pos..upd_pos + edit.text.len()) != Some(edit.text.as_bytes())
        {
            return false;
        }
        upd_pos += edit.text.len();
        base_pos = end;
    }
    let tail = &base[base_pos..];
    updated.as_bytes().get(upd_pos..) == Some(tail.as_bytes())
}
