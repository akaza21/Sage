//! Resumable, SHA-256-verified downloader for voice models and ONNX Runtime.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};

use crate::download_gate::run_single_flight;
pub use crate::download_http::VoiceDownloadProgress;
use crate::download_http::{
    DownloadPolicy, RemotePart, Transfer, atomic_replace, ensure_plain_directory, fetch_part,
};
use crate::download_resume::{
    is_verified_cached_file, remove_part_and_meta, resume_meta_path, write_verified_receipt,
};
use crate::error::VoiceError;
use crate::manifest::{OrtRuntimeSpec, VoicePaths, hex_lower, verify_file_digest};
use crate::models::{MEL_FEATURES, ModelFileSpec, VOICE_MODELS, VoiceModel};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn download_model(
    paths: &VoicePaths,
    model: &VoiceModel,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), VoiceError> {
    download_artifacts(
        paths,
        model,
        ort,
        MEL_FEATURES,
        DownloadPolicy::production(),
        cancel,
        on_progress,
    )
    .map_err(map_download_error)
}

#[cfg(any(test, feature = "test-support"))]
pub fn download_model_with_policy(
    paths: &VoicePaths,
    model: &VoiceModel,
    ort: OrtRuntimeSpec,
    mel: ModelFileSpec,
    policy: DownloadPolicy,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), VoiceError> {
    download_artifacts(paths, model, ort, mel, policy, cancel, on_progress)
        .map_err(map_download_error)
}

fn map_download_error(msg: String) -> VoiceError {
    if msg == "Download cancelled." {
        VoiceError::DownloadCancelled
    } else {
        VoiceError::DownloadFailed(msg)
    }
}

fn download_artifacts(
    paths: &VoicePaths,
    model: &VoiceModel,
    ort: OrtRuntimeSpec,
    mel: ModelFileSpec,
    policy: DownloadPolicy,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let ort_path = paths.ort_library_path(ort);
    let ort_verified = is_verified_cached_file(
        paths.root(),
        &ort_path,
        ort.library_filename,
        ort.expected_bytes,
        ort.sha256,
    );
    let mut wanted: Vec<(PathBuf, ModelFileSpec)> = vec![(paths.runtime_dir(), mel)];
    if paths.installed_dir(model).is_none() {
        let own = paths.model_dir(model);
        wanted.extend(model.files.iter().map(|file| (own.clone(), *file)));
    }
    let missing_files: Vec<(PathBuf, ModelFileSpec)> = wanted
        .into_iter()
        .filter(|(folder, spec)| {
            let final_path = folder.join(spec.filename);
            !is_verified_cached_file(
                paths.root(),
                &final_path,
                spec.filename,
                spec.expected_bytes,
                spec.sha256,
            )
        })
        .collect();

    // Verified warm cache hit: 0 HTTP requests, 0 payload bytes, 0 temp-dir writes.
    if ort_verified && missing_files.is_empty() {
        on_progress(VoiceDownloadProgress {
            stage: "ready".into(),
            bytes_downloaded: 0,
            total_bytes: 0,
            current_file: None,
            message: None,
        });
        return Ok(());
    }

    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.runtime_dir())?;
    ensure_plain_directory(&paths.temp_dir())?;

    let mut total_bytes = if ort_verified {
        0
    } else {
        ort.compressed_bytes
    };
    total_bytes += missing_files
        .iter()
        .map(|(_, spec)| spec.expected_bytes)
        .sum::<u64>();
    let mut completed = 0u64;

    if !ort_verified {
        let paths_cloned = paths.clone();
        let asset_key = format!("ort:{}:{}", ort.platform_id, ort.sha256);
        run_single_flight(
            paths.root(),
            asset_key,
            cancel,
            &mut on_progress,
            move |shared_cancel, emit| {
                let transfer = Transfer {
                    cancel: &shared_cancel,
                    completed,
                    total_bytes,
                    policy,
                };
                download_ort_runtime(&paths_cloned, ort, &transfer, emit)
            },
        )?;
        completed += ort.compressed_bytes;
    }

    for (folder, spec) in missing_files {
        if cancel.load(Ordering::Acquire) {
            return Err("Download cancelled.".into());
        }
        let final_path = folder.join(spec.filename);
        let paths_cloned = paths.clone();
        let asset_key = format!("file:{}:{}", spec.filename, spec.sha256);
        run_single_flight(
            paths.root(),
            asset_key,
            cancel,
            &mut on_progress,
            move |shared_cancel, emit| {
                let transfer = Transfer {
                    cancel: &shared_cancel,
                    completed,
                    total_bytes,
                    policy,
                };
                download_model_file(&paths_cloned, &final_path, spec, &transfer, emit)
            },
        )?;
        completed += spec.expected_bytes;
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
    let mut kept: Vec<PathBuf> = Vec::new();
    for file in others.flat_map(|other| other.files) {
        let part = paths.part_path(file);
        if part.exists() {
            kept.push(resume_meta_path(&part));
            kept.push(part);
        }
    }
    if kept.is_empty() {
        return remove_folder(&paths.temp_dir());
    }
    for entry in fs::read_dir(paths.temp_dir())? {
        let part = entry?.path();
        if !kept.contains(&part) {
            let _ = fs::remove_file(part);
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
    on_progress: &mut dyn FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let final_path = paths.ort_library_path(ort);
    if is_verified_cached_file(
        paths.root(),
        &final_path,
        ort.library_filename,
        ort.expected_bytes,
        ort.sha256,
    ) {
        return Ok(());
    }
    let deflate_part = paths.ort_part_path(ort);
    let name = ort.library_filename;
    let part = RemotePart {
        name,
        url: ort.archive_url,
        offset: ort.deflate_offset,
        bytes: ort.compressed_bytes,
        expected_sha256: ort.sha256,
    };
    fetch_part(&part, &deflate_part, transfer, on_progress)?;
    let note = format!("Extracting & verifying {name}…");
    on_progress(transfer.progress("verifying", name, part.bytes, Some(note)));

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let lib_part = paths.temp_dir().join(format!(
        "{}.{}.{seq}.part",
        ort.library_filename,
        std::process::id()
    ));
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
        let n = decoder.read(&mut buf).map_err(|err| {
            let _ = fs::remove_file(&lib_part);
            format!("Failed to decompress ONNX Runtime: {err}")
        })?;
        if n == 0 {
            break;
        }
        extracted += n as u64;
        if extracted > ort.expected_bytes {
            let _ = fs::remove_file(&lib_part);
            return Err("Decompressed ONNX Runtime exceeded expected size.".into());
        }
        hasher.update(&buf[..n]);
        out_file.write_all(&buf[..n]).map_err(|err| {
            let _ = fs::remove_file(&lib_part);
            format!("Failed to write ONNX Runtime: {err}")
        })?;
    }
    out_file
        .sync_all()
        .map_err(|err| format!("Failed to flush ONNX Runtime: {err}"))?;
    drop(out_file);

    let actual_sha = hex_lower(&hasher.finalize());
    if extracted != ort.expected_bytes || !actual_sha.eq_ignore_ascii_case(ort.sha256) {
        let _ = fs::remove_file(&lib_part);
        remove_part_and_meta(&deflate_part);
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

    atomic_replace(&lib_part, &final_path)?;
    write_verified_receipt(
        paths.root(),
        &final_path,
        ort.library_filename,
        ort.expected_bytes,
        ort.sha256,
    );
    remove_part_and_meta(&deflate_part);
    Ok(())
}

fn download_model_file(
    paths: &VoicePaths,
    final_path: &Path,
    spec: ModelFileSpec,
    transfer: &Transfer<'_>,
    on_progress: &mut dyn FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    if is_verified_cached_file(
        paths.root(),
        final_path,
        spec.filename,
        spec.expected_bytes,
        spec.sha256,
    ) {
        return Ok(());
    }
    let part_path = paths.part_path(&spec);
    let part = RemotePart {
        name: spec.filename,
        url: spec.url,
        offset: 0,
        bytes: spec.expected_bytes,
        expected_sha256: spec.sha256,
    };
    fetch_part(&part, &part_path, transfer, on_progress)?;
    let note = format!("Verifying {}…", spec.filename);
    on_progress(transfer.progress("verifying", spec.filename, part.bytes, Some(note)));

    if let Err(err) = verify_file_digest(&part_path, spec.expected_bytes, spec.sha256) {
        remove_part_and_meta(&part_path);
        return Err(format!(
            "Integrity check failed for {}: {err}",
            spec.filename
        ));
    }

    atomic_replace(&part_path, final_path)?;
    write_verified_receipt(
        paths.root(),
        final_path,
        spec.filename,
        spec.expected_bytes,
        spec.sha256,
    );
    remove_part_and_meta(&part_path);
    Ok(())
}
