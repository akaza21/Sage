use super::LIMITS;
use super::prompt_files::{DISPATCH_BYTES, TOTAL_BYTES as PROMPT_FILE_BYTES};
use crate::artifacts_media::{MAX_ARTIFACT_BLOB_BYTES, MAX_ARTIFACT_BLOB_CHUNK_BYTES};
use crate::error::{AppError, AppResult};

/// Images one prompt may carry; the composer attaches at most this many.
pub const PROMPT_IMAGE_COUNT: usize = 4;

/// An attached file as the user supplies it, before normalisation: a 4K or 5K
/// screenshot or a phone photo fits. Its header is checked against the pixel
/// bounds before any pixel is decoded.
pub const IMAGE_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
pub const IMAGE_UPLOAD_EDGE_PX: u32 = 8192;
pub const IMAGE_UPLOAD_PIXELS: u64 = 16_777_216;
pub const IMAGE_LABEL_BYTES: usize = 80;
/// Headroom the PNG decoder may take beside its raster for row buffers.
pub const PNG_DECODER_ROW_BYTES: usize = 1024 * 1024;
/// The largest image the store keeps.
pub const STORED_IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// The long edge an image is normalised to for an ACP image prompt. Claude's
/// vision input resizes anything longer than about 1568 px, so more pixels
/// carry nothing.
pub const PROMPT_IMAGE_EDGE_PX: u32 = 1568;
/// A normalised image stays PNG (lossless, best for screenshots) up to this
/// size; past it the smaller of PNG and a quality-85 JPEG is kept. A typical
/// 1568 px UI screenshot is 150-500 KiB as PNG.
pub const PROMPT_IMAGE_PNG_BYTES: usize = 512 * 1024;
pub const PROMPT_IMAGE_JPEG_QUALITY: u8 = 85;
/// Decoded bytes of every normalised image in one prompt together, and so of
/// any one image: three or four normalised screenshots.
pub const PROMPT_IMAGE_TOTAL_BYTES: usize = 1024 * 1024;
/// Codex and Pi repeat each prompt image inside their own events, as base64
/// in one inbound JSON line that must fit the ordinary frame. The images of
/// one prompt to them, and so any one image, total at most this.
pub const ECHOED_PROMPT_IMAGE_TOTAL_BYTES: usize = 600 * 1024;
/// The long edge of the transcript copy of a sent image too large to keep
/// whole: legible in the transcript, a quarter of the prompt's pixels.
pub const IMAGE_PREVIEW_EDGE_PX: u32 = 768;
/// JSON escapes a byte to at most six (a control character as `\u001b`).
pub const JSON_ESCAPE_MAX_BYTES: usize = 6;

const fn base64_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// The JSON-RPC envelope of a `session/prompt` frame: ids, keys, MIME types
/// and the per-block base64 padding of every image and file.
pub const PROMPT_FRAME_ENVELOPE_BYTES: usize = 4096;
/// The one outbound frame class larger than `WireLimits::frame_bytes`: an
/// ACP `session/prompt` request carrying images.
/// Inbound frames keep the ordinary bound.
pub const PROMPT_FRAME_BYTES: usize = base64_len(PROMPT_IMAGE_TOTAL_BYTES)
    + JSON_ESCAPE_MAX_BYTES * DISPATCH_BYTES
    + PROMPT_FRAME_ENVELOPE_BYTES;
/// Egress bytes held back for one queued prompt frame and its delimiter, on
/// top of the ordinary data lane, so a prompt is never refused because other
/// data frames are queued.
pub const PROMPT_EGRESS_RESERVE_BYTES: usize = PROMPT_FRAME_BYTES + 1;

pub const NORMALIZED_IMAGE_ENVELOPE_BYTES: usize = 256;
/// Decoded bytes of the transcript copy of one sent image: the most whose
/// base64 still fits one normalized item with its envelope.
pub const IMAGE_PREVIEW_BYTES: usize =
    (LIMITS.wire.normalized_item_bytes as usize - NORMALIZED_IMAGE_ENVELOPE_BYTES) / 4 * 3;
pub const PROMPT_INTENT_OVERHEAD_BYTES: usize = 8192;
/// Each queue a prompt passes through holds one of this size.
pub const PROMPT_INTENT_BYTES: usize = PROMPT_IMAGE_TOTAL_BYTES
    + PROMPT_IMAGE_COUNT * IMAGE_PREVIEW_BYTES
    + DISPATCH_BYTES
    + PROMPT_INTENT_OVERHEAD_BYTES;

/// Attachment upload chunk size negotiated on capable remote peers (`#1416`).
pub const REMOTE_STAGE_CHUNK_BYTES: usize = PROMPT_IMAGE_PNG_BYTES;
/// Legacy remote prompt attachment chunk size for older peers (`#1416`).
pub const LEGACY_REMOTE_STAGE_CHUNK_BYTES: usize = 48 * 1024;
/// Bounded concurrent attachment staging window on capable peers (`#1416`).
pub const MAX_CONCURRENT_ATTACHMENT_CHUNKS: usize = 4;
/// Pending attachment staging bytes allowed in flight at once (`#1416`).
pub const MAX_PENDING_ATTACHMENT_STAGE_BYTES: usize = 2 * 1024 * 1024;

/// Header/metadata probe slice size for remote media without whole-file assembly (`#1419`).
pub const MEDIA_HEADER_PROBE_BYTES: usize = 64 * 1024;
/// Default single-range slice for HTTP 206 / small remote media previews (`#1419`).
pub const MEDIA_PREVIEW_RANGE_DEFAULT_BYTES: usize = 256 * 1024;
/// Upper bound of any single remote media range read (`#1419`).
pub const MEDIA_PREVIEW_RANGE_MAX_BYTES: usize = MAX_ARTIFACT_BLOB_CHUNK_BYTES;
/// Maximum pixel edge for chat/right-pane raster thumbnails (`#1419`, `#1391`).
pub const THUMBNAIL_PREVIEW_MAX_EDGE_PX: u32 = 512;
/// Host-scoped bounded thumbnail cache cap (`#1419`).
pub const THUMBNAIL_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

/// Validated byte range for a remote media blob or workspace preview read (`#1419`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaByteRange {
    pub offset: u64,
    pub len: usize,
    pub total_bytes: u64,
    pub eof: bool,
}

/// Validates and clamps a media byte range request, rejecting malformed ranges (`#1419`).
///
/// `offset == total_bytes` is permitted and returns an empty slice with `eof = true`;
/// `max_bytes == 0` or `offset > total_bytes` fail closed with `AppError::InvalidRequest`.
pub fn validate_media_byte_range(
    offset: u64,
    max_bytes: usize,
    total_bytes: u64,
    limit_bytes: usize,
) -> AppResult<MediaByteRange> {
    if max_bytes == 0 {
        return Err(AppError::InvalidRequest(
            "malformed byte range: max_bytes must be positive".into(),
        ));
    }
    if total_bytes > limit_bytes as u64 {
        return Err(AppError::ResourceLimit(format!(
            "media payload exceeds {} limit",
            byte_size(limit_bytes)
        )));
    }
    if offset > total_bytes {
        return Err(AppError::InvalidRequest(
            "malformed byte range: offset exceeds total bytes".into(),
        ));
    }
    let remaining = total_bytes - offset;
    let cap = max_bytes.min(MEDIA_PREVIEW_RANGE_MAX_BYTES) as u64;
    let len = remaining.min(cap) as usize;
    let eof = offset.saturating_add(len as u64) >= total_bytes;
    Ok(MediaByteRange {
        offset,
        len,
        total_bytes,
        eof,
    })
}

pub fn byte_size(bytes: usize) -> String {
    if bytes.is_multiple_of(1024 * 1024) {
        format!("{} MiB", bytes / (1024 * 1024))
    } else {
        format!("{} KiB", bytes / 1024)
    }
}

const _: () = assert!(
    PROMPT_FRAME_BYTES > LIMITS.wire.frame_bytes as usize
        && PROMPT_IMAGE_PNG_BYTES <= PROMPT_IMAGE_TOTAL_BYTES
        && ECHOED_PROMPT_IMAGE_TOTAL_BYTES <= PROMPT_IMAGE_TOTAL_BYTES
        && PROMPT_IMAGE_PNG_BYTES <= ECHOED_PROMPT_IMAGE_TOTAL_BYTES
        // The echo of every image leaves room for the prompt text; a text
        // whose escaped echo would not fit is refused when the turn is sent.
        && base64_len(ECHOED_PROMPT_IMAGE_TOTAL_BYTES) + DISPATCH_BYTES + PROMPT_FRAME_ENVELOPE_BYTES
            <= LIMITS.wire.frame_bytes as usize
        && PROMPT_IMAGE_TOTAL_BYTES <= STORED_IMAGE_BYTES
        && STORED_IMAGE_BYTES <= IMAGE_UPLOAD_BYTES
        && IMAGE_PREVIEW_EDGE_PX <= PROMPT_IMAGE_EDGE_PX
        && PROMPT_FILE_BYTES <= DISPATCH_BYTES
        && PROMPT_INTENT_BYTES < LIMITS.queues.driver_data_bytes as usize
        && base64_len(IMAGE_PREVIEW_BYTES) + NORMALIZED_IMAGE_ENVELOPE_BYTES
            <= LIMITS.wire.normalized_item_bytes as usize
        && LEGACY_REMOTE_STAGE_CHUNK_BYTES < REMOTE_STAGE_CHUNK_BYTES
        && REMOTE_STAGE_CHUNK_BYTES <= MAX_PENDING_ATTACHMENT_STAGE_BYTES
        && MAX_CONCURRENT_ATTACHMENT_CHUNKS * REMOTE_STAGE_CHUNK_BYTES
            <= MAX_PENDING_ATTACHMENT_STAGE_BYTES
        && MEDIA_HEADER_PROBE_BYTES <= MEDIA_PREVIEW_RANGE_DEFAULT_BYTES
        && MEDIA_PREVIEW_RANGE_DEFAULT_BYTES <= MEDIA_PREVIEW_RANGE_MAX_BYTES
        && MEDIA_PREVIEW_RANGE_MAX_BYTES <= MAX_ARTIFACT_BLOB_BYTES
        && THUMBNAIL_PREVIEW_MAX_EDGE_PX <= IMAGE_PREVIEW_EDGE_PX
);
