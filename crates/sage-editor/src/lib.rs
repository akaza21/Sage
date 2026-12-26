//! Portable editor documents, buffered saves and workspace replacement.

mod content;
mod document;
mod filesystem;
mod persistence;
mod projection;
mod rebase;
mod replace;
mod resource;
mod save;
mod save_direct;
mod untitled;

pub use content::{
    CHUNKED_DISPLAY_LINE_BYTES, LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, LARGE_FILE_MAX_LINE_BYTES,
    LargeFileProfile, MAX_SAFE_SINGLE_LINE_BYTES, SaveFormatOptions, canonicalize_editor_content,
    chunk_long_lines_for_display,
};
pub use document::{
    DiskBaseline, discard_document, open_document, open_document_with_stat, read_disk_baseline,
    revert_document, snapshot_buffer, stat_disk_file, version_on_disk, version_to_replace,
};
pub use filesystem::DiskFileStat;
pub use persistence::EditorPersistence;
pub use projection::ABSENT_FINGERPRINT;
pub use rebase::rebase_buffer;
pub use replace::{
    DiskReplace, ReplaceSource, read_for_replace, replace_on_disk, replaced_file_text,
};
pub use save::{recover_pending_saves, recovered_buffers, save_document};
pub use save_direct::{save_direct, save_direct_with_before_swap_hook, save_direct_with_stat};
pub use untitled::{keep_untitled, open_untitled};
