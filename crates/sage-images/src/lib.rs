//! Images attached to a Chat: the typed attachment reference, admission of
//! the images a harness sends, and the image artifact store beside the
//! database, with normalisation, chip thumbnails, sent-image retirement and
//! startup reconciliation.
//!
//! Invariant: no Tauri, no `AppState` and no `#[tauri::command]`. The upload
//! commands live in the app (`image_artifacts_commands`), which owns the
//! active Project and calls the functions here with explicit arguments.

pub mod admit;
pub mod attachment;
mod bmp;
mod files;
mod gc;
mod normalize;
mod store;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod thumbnail;
mod work;

pub use bmp::bmp_to_png;
pub use files::remove_image_file;
pub use gc::{artifact_files_intact, sweep_artifact_directory};
pub use normalize::{
    Bounds, Normalized, PREVIEW as PREVIEW_IMAGE_BOUNDS, PROMPT as PROMPT_IMAGE_BOUNDS,
    normalize as normalize_image,
};
pub use store::{
    WrittenImage, canonical_artifact_id, expected_mime, full_path, normalize_upload,
    read_full_file, read_thumbnail_file, remove_artifact_files, thumb_path, validate_root,
    write_image_files,
};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{TEST_PNG, noise_png, png_dimensions, screenshot_png};
pub use thumbnail::encode_bgra_snapshot_jpeg;
#[cfg(feature = "test-support")]
pub use work::image_work_available;
pub use work::image_work_permit;

pub const ECHOED_PROMPT_IMAGE_BOUNDS: Bounds = Bounds {
    bytes: sage_core::limits::ECHOED_PROMPT_IMAGE_TOTAL_BYTES,
    ..PROMPT_IMAGE_BOUNDS
};
