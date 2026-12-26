use std::{fs, path::Path};

use sage_core::error::AppResult;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::files::read_image_file;
use crate::normalize::invalid;
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::STORED_IMAGE_BYTES;
/// A stored full image is read back within the store bound.
const FULL_LIMIT: u64 = STORED_IMAGE_BYTES as u64;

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

pub fn canonical_artifact_id(artifact_id: &str) -> AppResult<()> {
    let id = Uuid::parse_str(artifact_id).map_err(|_| invalid("image artifact id is invalid"))?;
    if id.to_string() != artifact_id {
        return Err(invalid("image artifact id is not canonical"));
    }
    Ok(())
}

pub fn read_full_file(
    root: &Path,
    artifact_id: &str,
    length: i64,
    hash: &str,
) -> AppResult<Vec<u8>> {
    let bytes = read_image_file(&root.join(format!("{artifact_id}.full")), FULL_LIMIT)?;
    if bytes.len() != length as usize || format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(invalid("image artifact is missing or corrupt"));
    }
    Ok(bytes)
}

pub fn expected_mime(media_type: ImageMediaType) -> AppResult<&'static str> {
    match media_type {
        ImageMediaType::Webp => Err(invalid("outgoing WebP is unsupported")),
        _ => Ok(media_type.as_str()),
    }
}
