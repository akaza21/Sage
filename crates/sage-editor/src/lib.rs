//! Portable editor documents, buffered saves and workspace replacement.

mod content;
mod document;
mod filesystem;
mod persistence;
mod projection;
mod range_patch;
mod rebase;
mod replace;
mod resource;
mod save;
mod save_direct;
mod save_direct_create;
mod snapshot_cache;
mod untitled;

pub use content::{
    CHUNKED_DISPLAY_LINE_BYTES, ChunkedText, LARGE_FILE_DISABLE_HIGHLIGHT_BYTES,
    LARGE_FILE_MAX_LINE_BYTES, LargeFileProfile, MAX_SAFE_SINGLE_LINE_BYTES, SaveFormatOptions,
    canonicalize_editor_content, canonicalize_editor_content_checked, chunk_long_lines_for_display,
};
pub use document::{
    ConditionalOpen, DiskBaseline, TrustedStatHint, discard_document, open_document,
    open_document_if_changed, open_document_with_stat, read_disk_baseline, revert_document,
    snapshot_buffer, stat_disk_file, version_on_disk, version_to_replace,
};
pub use filesystem::DiskFileStat;
pub use persistence::EditorPersistence;
pub use projection::ABSENT_FINGERPRINT;
pub use range_patch::{
    LineRangeEdit, MAX_RANGE_EDIT_PAYLOAD_BYTES, MAX_RANGE_EDITS, RangePatchFallback,
    RangeSaveOutcome, RangeSaveRequest, TextRangeEdit, apply_range_edits,
    apply_verified_range_edits, compute_single_range_edit, resolve_line_range_edits,
    save_ranges_direct_with_stat, should_use_range_edits, validate_range_edits,
};
pub use rebase::rebase_buffer;
pub use replace::{
    DiskReplace, ReplaceSource, read_for_replace, replace_on_disk, replaced_file_text,
};
pub use save::{recover_pending_saves, recovered_buffers};
pub use save_direct::{
    DirectSaveOutcome, save_direct, save_direct_checked_with_stat,
    save_direct_with_before_swap_hook, save_direct_with_stat,
};
pub use snapshot_cache::{CapturedRevision, RevisionSnapshotSlot};
pub use untitled::{keep_untitled, open_untitled};
