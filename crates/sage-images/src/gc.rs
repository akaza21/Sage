use std::{fs, path::Path};

use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::files::{read_image_file, remove_image_file};

use super::store::{full_path, thumb_path};

fn verify_file(path: &Path, expected_length: i64, expected_hash: &str, cap: u64) -> AppResult<()> {
    if expected_length <= 0 || expected_length as u64 > cap {
        return Err(AppError::InvalidRequest(
            "image artifact metadata is invalid".into(),
        ));
    }
    let bytes = read_image_file(path, cap)?;
    if bytes.len() != expected_length as usize
        || format!("{:x}", Sha256::digest(&bytes)) != expected_hash
    {
        return Err(AppError::InvalidRequest(
            "image artifact file is missing or corrupt".into(),
        ));
    }
    Ok(())
}

fn artifact_id(file_name: &str) -> Option<(&str, bool)> {
    let (id, full) = if let Some(id) = file_name.strip_suffix(".full") {
        (id, true)
    } else {
        (file_name.strip_suffix(".thumb")?, false)
    };
    let uuid = Uuid::parse_str(id).ok()?;
    (uuid.to_string() == id).then_some((id, full))
}

fn owned_stage(file_name: &str) -> bool {
    let Some(without_stage) = file_name.strip_suffix(".stage") else {
        return false;
    };
    let Some((artifact, nonce)) = without_stage.rsplit_once('.') else {
        return false;
    };
    artifact_id(artifact).is_some()
        && Uuid::parse_str(nonce).is_ok_and(|id| id.to_string() == nonce)
}

pub fn artifact_files_intact(
    root: &Path,
    id: &str,
    retired: bool,
    full: (i64, &str),
    thumbnail: (i64, &str),
) -> bool {
    let full_ok = retired
        || verify_file(
            &full_path(root, id),
            full.0,
            full.1,
            sage_core::limits::STORED_IMAGE_BYTES as u64,
        )
        .is_ok();
    let thumb_ok = verify_file(&thumb_path(root, id), thumbnail.0, thumbnail.1, 256 * 1024).is_ok();
    full_ok && thumb_ok
}

pub fn sweep_artifact_directory(
    root: &Path,
    mut lifecycle: impl FnMut(&str) -> AppResult<Option<String>>,
) -> AppResult<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if owned_stage(name) {
            remove_image_file(&entry.path())?;
            continue;
        }
        let Some((id, full)) = artifact_id(name) else {
            continue;
        };
        let lifecycle = lifecycle(id)?;
        if lifecycle.is_none() || (full && lifecycle.as_deref() == Some("retired")) {
            remove_image_file(&entry.path())?;
        }
    }
    Ok(())
}
