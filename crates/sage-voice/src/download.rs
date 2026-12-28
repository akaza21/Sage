//! Resumable, SHA-256-verified downloader for voice models and ONNX Runtime.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};

pub use crate::download_http::VoiceDownloadProgress;
use crate::download_http::{
    RemotePart, Transfer, atomic_replace, ensure_plain_directory, fetch_part,
};
use crate::error::VoiceError;
use crate::manifest::{
    OrtRuntimeSpec, VoicePaths, file_matches_size, hex_lower, verify_file_digest,
};
use crate::models::{MEL_FEATURES, ModelFileSpec, VOICE_MODELS, VoiceModel};

pub fn download_model(
    paths: &VoicePaths,
    model: &VoiceModel,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), VoiceError> {
    download_artifacts(paths, model, ort, cancel, on_progress).map_err(|msg| {
        if msg == "Download cancelled." {
            VoiceError::DownloadCancelled
        } else {
            VoiceError::DownloadFailed(msg)
        }
    })
}

fn download_artifacts(
    paths: &VoicePaths,
    model: &VoiceModel,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.runtime_dir())?;
    ensure_plain_directory(&paths.temp_dir())?;

    let total_bytes = paths.missing_download_bytes(ort, model);
    let mut transfer = Transfer {
        cancel,
        completed: 0,
        total_bytes,
    };
    if !file_matches_size(&paths.ort_library_path(ort), ort.expected_bytes) {
        download_ort_runtime(paths, ort, &transfer, &mut on_progress)?;
        transfer.completed += ort.compressed_bytes;
    }
    let mut wanted = vec![(paths.runtime_dir(), MEL_FEATURES)];
    if paths.installed_dir(model).is_none() {
        let own = paths.model_dir(model);
        wanted.extend(model.files.iter().map(|file| (own.clone(), *file)));
    }
    for (folder, spec) in wanted {
        let final_path = folder.join(spec.filename);
        if file_matches_size(&final_path, spec.expected_bytes) {
            continue;
        }
        transfer.check_cancelled()?;
        download_model_file(paths, &final_path, spec, &transfer, &mut on_progress)?;
        transfer.completed += spec.expected_bytes;
    }

    let _ = remove_parts(paths, model);
    on_progress(VoiceDownloadProgress {
        stage: "ready".into(),
        bytes_downloaded: total_bytes,
        total_bytes,
        current_file: None,
        message: None,
    });
    Ok(())
}

pub fn delete_model(paths: &VoicePaths, model: &VoiceModel) -> io::Result<()> {
    remove_folder(&paths.model_dir(model))?;
    remove_parts(paths, model)?;
    delete_unused_engine(paths)
}

fn remove_parts(paths: &VoicePaths, model: &VoiceModel) -> io::Result<()> {
    let others = VOICE_MODELS.iter().filter(|other| *other != model);
    let kept: Vec<_> = others
        .flat_map(|other| other.files)
        .map(|file| paths.part_path(file))
        .filter(|part| part.exists())
        .collect();
    if kept.is_empty() {
        return remove_folder(&paths.temp_dir());
    }
    for entry in fs::read_dir(paths.temp_dir())? {
        let part = entry?.path();
        if !kept.contains(&part) {
            fs::remove_file(part)?;
        }
    }
    Ok(())
}

pub fn delete_unused_engine(paths: &VoicePaths) -> io::Result<()> {
    let mut models = VOICE_MODELS.iter();
    if paths.has_shared_folder() || models.any(|model| paths.has_model_files(model)) {
        return Ok(());
    }
    remove_folder(&paths.runtime_dir())
}

fn remove_folder(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn download_ort_runtime(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    transfer: &Transfer<'_>,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let deflate_part = paths.ort_part_path(ort);
    let name = ort.library_filename;
    let part = RemotePart {
        name,
        url: ort.archive_url,
        offset: ort.deflate_offset,
        bytes: ort.compressed_bytes,
    };
    fetch_part(&part, &deflate_part, transfer, on_progress)?;
    let note = format!("Extracting & verifying {name}…");
    on_progress(transfer.progress("verifying", name, part.bytes, Some(note)));

    let lib_part = paths
        .temp_dir()
        .join(format!("{}.part", ort.library_filename));
    let raw_file =
        File::open(&deflate_part).map_err(|err| format!("Failed to open ORT stream: {err}"))?;
    let mut decoder = DeflateDecoder::new(raw_file);
    let mut out_file = File::create(&lib_part)
        .map_err(|err| format!("Failed to create {}: {err}", lib_part.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut extracted = 0u64;
    loop {
        transfer.check_cancelled().inspect_err(|_| {
            let _ = fs::remove_file(&lib_part);
        })?;
        let n = decoder
            .read(&mut buf)
            .map_err(|err| format!("Failed to decompress ONNX Runtime: {err}"))?;
        if n == 0 {
            break;
        }
        extracted += n as u64;
        if extracted > ort.expected_bytes {
            let _ = fs::remove_file(&lib_part);
            return Err("Decompressed ONNX Runtime exceeded expected size.".into());
        }
        hasher.update(&buf[..n]);
        out_file
            .write_all(&buf[..n])
            .map_err(|err| format!("Failed to write ONNX Runtime: {err}"))?;
    }
    out_file
        .sync_all()
        .map_err(|err| format!("Failed to flush ONNX Runtime: {err}"))?;
    drop(out_file);

    let actual_sha = hex_lower(&hasher.finalize());
    if extracted != ort.expected_bytes || !actual_sha.eq_ignore_ascii_case(ort.sha256) {
        let _ = fs::remove_file(&lib_part);
        let _ = fs::remove_file(&deflate_part);
        return Err(format!(
            "ONNX Runtime integrity check failed (bytes {extracted}/{}, sha256 {actual_sha}).",
            ort.expected_bytes
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&lib_part, fs::Permissions::from_mode(0o755));
    }

    atomic_replace(&lib_part, &paths.ort_library_path(ort))?;
    let _ = fs::remove_file(&deflate_part);
    Ok(())
}

fn download_model_file(
    paths: &VoicePaths,
    final_path: &Path,
    spec: ModelFileSpec,
    transfer: &Transfer<'_>,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let part_path = paths.part_path(&spec);
    let part = RemotePart {
        name: spec.filename,
        url: spec.url,
        offset: 0,
        bytes: spec.expected_bytes,
    };
    fetch_part(&part, &part_path, transfer, on_progress)?;
    let note = format!("Verifying {}…", spec.filename);
    on_progress(transfer.progress("verifying", spec.filename, part.bytes, Some(note)));

    if let Err(err) = verify_file_digest(&part_path, spec.expected_bytes, spec.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "Integrity check failed for {}: {err}",
            spec.filename
        ));
    }

    atomic_replace(&part_path, final_path)
}
