pub mod admit;
pub mod attachment;
mod bmp;
mod files;
mod media_probe;
mod media_probe_av;
mod normalize;
mod store;
mod thumbnail;

pub use bmp::bmp_to_png;
pub use files::remove_image_file;
pub use media_probe::{
    ImageHeaderFormat, ImageHeaderInfo, MediaPrefixInfo, probe_image_header, probe_media_blob,
    probe_media_prefix,
};
pub use normalize::{
    Bounds, Normalized, PROMPT as PROMPT_IMAGE_BOUNDS, may_be_reduced,
    normalize as normalize_image, transcript_copy,
};
pub use store::{canonical_artifact_id, expected_mime, read_full_file, validate_root};
pub use thumbnail::{
    encode_bgra_png, encode_bgra_snapshot_jpeg, encode_bgra_thumbnail_png, encode_image_thumbnail,
};

pub const ECHOED_PROMPT_IMAGE_BOUNDS: Bounds = Bounds {
    bytes: sage_core::limits::ECHOED_PROMPT_IMAGE_TOTAL_BYTES,
    ..PROMPT_IMAGE_BOUNDS
};
