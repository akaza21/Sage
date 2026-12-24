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

pub use content::SaveFormatOptions;
pub use document::{
    discard_document, open_document, revert_document, snapshot_buffer, version_on_disk,
};
pub use persistence::EditorPersistence;
pub use projection::ABSENT_FINGERPRINT;
pub use rebase::rebase_buffer;
pub use replace::{
    DiskReplace, ReplaceSource, read_for_replace, replace_on_disk, replaced_file_text,
};
pub use save::{recover_pending_saves, recovered_buffers, save_document};
