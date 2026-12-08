use std::{fs, path::Path};

use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::thumbnail::square_thumbnail;
use crate::{
    attachment::{ImageAttachedContext, ImageAttachmentKind, MAX_OUTGOING_IMAGE_BYTES},
    files::{read_image_file, remove_image_file},
};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::{
    IMAGE_UPLOAD_BYTES, STORED_IMAGE_BYTES, STORED_IMAGE_EDGE_PX, STORED_IMAGE_PIXELS,
    STORED_THUMBNAIL_EDGE_PX,
};
/// A stored full image is read back within the store bound.
const FULL_LIMIT: u64 = STORED_IMAGE_BYTES as u64;
/// A chip thumbnail is read back within this bound.
const THUMBNAIL_LIMIT: u64 = 64 * 1024;

pub struct WrittenImage {
    pub context: ImageAttachedContext,
    pub thumbnail_bytes: i64,
    pub thumbnail_sha256: String,
    root: std::path::PathBuf,
}

impl WrittenImage {
    pub fn discard(self) {
        let _ = fs::remove_file(full_path(&self.root, &self.context.artifact_id));
        let _ = fs::remove_file(thumb_path(&self.root, &self.context.artifact_id));
    }
}

pub fn write_image_files(
    root: &Path,
    media_type: ImageMediaType,
    bytes: &[u8],
    label: &str,
) -> AppResult<WrittenImage> {
    if bytes.is_empty() || bytes.len() > IMAGE_UPLOAD_BYTES {
        return Err(AppError::InvalidRequest(format!(
            "image is larger than the {} upload limit",
            sage_core::limits::byte_size(IMAGE_UPLOAD_BYTES)
        )));
    }
    if label.is_empty()
        || label.len() > sage_core::limits::IMAGE_LABEL_BYTES
        || label
            .chars()
            .any(sage_acp_protocol::contract::has_unsafe_display_character)
    {
        return Err(invalid("image label is invalid"));
    }
    if !matches!(media_type, ImageMediaType::Png | ImageMediaType::Jpeg)
        || (media_type == ImageMediaType::Png && !bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        || (media_type == ImageMediaType::Jpeg
            && (!bytes.starts_with(b"\xff\xd8") || !bytes.ends_with(b"\xff\xd9")))
    {
        return Err(invalid("outgoing image type is unsupported or mismatched"));
    }
    let normalized = normalize_upload(media_type, bytes)?;
    let (media_type, bytes) = normalized.as_ref().map_or((media_type, bytes), |image| {
        (image.media_type, image.bytes.as_slice())
    });
    let (width, height, thumbnail) = admit(media_type, bytes)?;
    validate_root(root)?;
    let id = Uuid::new_v4().to_string();
    let hash = format!("{:x}", Sha256::digest(bytes));
    let stage = root.join(format!("{id}.full.{}.stage", Uuid::new_v4()));
    let final_path = full_path(root, &id);
    let thumb_stage = root.join(format!("{id}.thumb.{}.stage", Uuid::new_v4()));
    let thumb_final = thumb_path(root, &id);
    let stored = (|| -> AppResult<()> {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        let mut thumb = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&thumb_stage)?;
        thumb.write_all(&thumbnail)?;
        thumb.sync_all()?;
        fs::rename(&stage, &final_path)?;
        fs::rename(&thumb_stage, &thumb_final)?;
        Ok(())
    })();
    if stored.is_err() {
        let _ = fs::remove_file(&stage);
        let _ = fs::remove_file(&thumb_stage);
        let _ = fs::remove_file(&final_path);
        let _ = fs::remove_file(&thumb_final);
    }
    stored?;
    Ok(WrittenImage {
        context: ImageAttachedContext {
            kind: ImageAttachmentKind::Image,
            artifact_id: id,
            media_type,
            width,
            height,
            byte_length: bytes.len() as u32,
            sha256: hash,
            label: label.into(),
        },
        thumbnail_bytes: thumbnail.len() as i64,
        thumbnail_sha256: format!("{:x}", Sha256::digest(&thumbnail)),
        root: root.to_path_buf(),
    })
}

/// An image past the stored bounds (a 4K screenshot, say) is normalised
/// instead of refused; one within them is kept byte for byte for every
/// harness, and an image prompt normalises it again when it is sent.
pub fn normalize_upload(
    media_type: ImageMediaType,
    bytes: &[u8],
) -> AppResult<Option<super::normalize::Normalized>> {
    if !matches!(media_type, ImageMediaType::Png | ImageMediaType::Jpeg) {
        return Err(invalid("outgoing image type is unsupported or mismatched"));
    }
    let (width, height) = super::normalize::dimensions(media_type, bytes)?;
    if bytes.len() <= MAX_OUTGOING_IMAGE_BYTES as usize && valid_dimensions(width, height) {
        return Ok(None);
    }
    super::normalize::normalize(media_type, bytes, super::normalize::STORED).map(Some)
}

/// The stored dimensions and chip thumbnail of an image within the stored
/// bounds; decoding the thumbnail also proves every pixel is readable.
fn admit(media_type: ImageMediaType, bytes: &[u8]) -> AppResult<(u32, u32, Vec<u8>)> {
    let (width, height) = super::normalize::dimensions(media_type, bytes)?;
    if !valid_dimensions(width, height) {
        return Err(invalid("image dimensions are unsupported"));
    }
    let thumbnail = square_thumbnail(media_type, bytes, STORED_THUMBNAIL_EDGE_PX)?;
    Ok((width, height, thumbnail))
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= STORED_IMAGE_EDGE_PX
        && height <= STORED_IMAGE_EDGE_PX
        && u64::from(width) * u64::from(height) <= STORED_IMAGE_PIXELS
}

fn invalid(message: &str) -> AppError {
    AppError::InvalidRequest(message.into())
}

pub fn validate_root(root: &Path) -> AppResult<()> {
    if !root.is_absolute()
        || root.file_name().and_then(|name| name.to_str()) != Some("image-artifacts")
    {
        return Err(invalid("image artifact root is not canonical"));
    }
    fs::create_dir_all(root)?;
    let metadata = fs::symlink_metadata(root)?;
    #[cfg(unix)]
    let aliased = metadata.file_type().is_symlink();
    #[cfg(windows)]
    let aliased = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    };
    if aliased || !metadata.is_dir() {
        return Err(invalid(
            "image artifact root is an alias or not a directory",
        ));
    }
    Ok(())
}

pub fn full_path(root: &Path, id: &str) -> std::path::PathBuf {
    root.join(format!("{id}.full"))
}

pub fn thumb_path(root: &Path, id: &str) -> std::path::PathBuf {
    root.join(format!("{id}.thumb"))
}

pub fn canonical_artifact_id(artifact_id: &str, random: bool) -> AppResult<()> {
    let id = Uuid::parse_str(artifact_id).map_err(|_| invalid("image artifact id is invalid"))?;
    if id.to_string() != artifact_id || (random && id.get_version() != Some(uuid::Version::Random))
    {
        return Err(invalid("image artifact id is not canonical"));
    }
    Ok(())
}

pub fn remove_artifact_files(root: &Path, artifact_id: &str) -> AppResult<()> {
    remove_image_file(&full_path(root, artifact_id))?;
    remove_image_file(&thumb_path(root, artifact_id))
}

pub fn read_thumbnail_file(
    root: &Path,
    artifact_id: &str,
    length: i64,
    hash: &str,
) -> AppResult<Vec<u8>> {
    let bytes = read_image_file(&thumb_path(root, artifact_id), THUMBNAIL_LIMIT)?;
    if bytes.len() as i64 != length || format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(invalid("image thumbnail is missing or corrupt"));
    }
    Ok(bytes)
}

pub fn read_full_file(
    root: &Path,
    artifact_id: &str,
    length: i64,
    hash: &str,
) -> AppResult<Vec<u8>> {
    let bytes = read_image_file(&full_path(root, artifact_id), FULL_LIMIT)?;
    if bytes.len() != length as usize || format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(invalid("image artifact is missing or corrupt"));
    }
    Ok(bytes)
}

pub fn expected_mime(media_type: ImageMediaType) -> AppResult<&'static str> {
    match media_type {
        ImageMediaType::Png => Ok("image/png"),
        ImageMediaType::Jpeg => Ok("image/jpeg"),
        ImageMediaType::Webp => Err(invalid("outgoing WebP is unsupported")),
    }
}
