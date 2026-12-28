use std::path::Path;

use crate::error::VoiceError;
use crate::manifest::{VoicePaths, verify_file_digest};
use crate::models::{ModelFileSpec, VOICE_MODELS, VoiceModel};

pub fn check_shared_folder(folder: &Path, own_root: &Path) -> Result<Vec<VoiceModel>, VoiceError> {
    let resolved = (folder.canonicalize().ok()).zip(own_root.canonicalize().ok());
    if resolved.is_some_and(|(folder, own_root)| folder.starts_with(own_root)) {
        return Err(VoiceError::FolderIsSages);
    }
    let entries = std::fs::read_dir(folder).map_err(|source| VoiceError::ReadArtifact {
        path: folder.display().to_string(),
        source,
    })?;
    let holds_gguf = entries.flatten().any(|entry| {
        let extension = entry.path().extension().map(|e| e.to_ascii_lowercase());
        extension.is_some_and(|extension| extension == "gguf")
    });

    let mut usable = Vec::new();
    let mut reason = None;
    for model in VOICE_MODELS {
        for place in VoicePaths::places_in(folder, model) {
            let (found, missing): (Vec<&ModelFileSpec>, Vec<&ModelFileSpec>) =
                (model.files.iter()).partition(|file| place.join(file.filename).is_file());
            if found.is_empty() {
                continue;
            }
            if let Some(file) = missing.first() {
                reason.get_or_insert(VoiceError::FolderMissesFile {
                    model: model.name,
                    file: file.filename,
                });
                continue;
            }
            let is_sages_version = found.iter().all(|file| {
                let path = place.join(file.filename);
                verify_file_digest(&path, file.expected_bytes, file.sha256).is_ok()
            });
            if is_sages_version {
                usable.push(*model);
                break;
            }
            reason = Some(VoiceError::FolderHasOtherVersion(model.name));
        }
    }
    if !usable.is_empty() {
        return Ok(usable);
    }
    Err(reason.unwrap_or(if holds_gguf {
        VoiceError::FolderHoldsGguf
    } else {
        VoiceError::FolderHasNoModel
    }))
}
