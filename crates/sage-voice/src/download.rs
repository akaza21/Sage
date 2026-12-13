//! Resumable, SHA-256-verified downloader for Parakeet TDT v3 weights and ONNX Runtime.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::DeflateDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::download_http::{
    CopyProgress, atomic_replace, copy_with_progress, ensure_plain_directory,
    open_allowlisted_stream,
};
use crate::error::VoiceError;
use crate::manifest::{
    ModelFileSpec, OrtRuntimeSpec, PARAKEET_V3_FILES, VoicePaths, file_matches_size, hex_lower,
    total_download_bytes, verify_file_digest,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDownloadProgress {
    pub stage: String,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub current_file: Option<String>,
    pub message: Option<String>,
}

pub fn download_all_artifacts(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), VoiceError> {
    download_all_artifacts_inner(paths, ort, cancel, on_progress).map_err(|msg| {
        if msg == "Download cancelled." {
            VoiceError::DownloadCancelled
        } else {
            VoiceError::DownloadFailed(msg)
        }
    })
}

fn download_all_artifacts_inner(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.model_dir())?;
    ensure_plain_directory(&paths.runtime_dir())?;
    ensure_plain_directory(&paths.temp_dir())?;

    let total_bytes = total_download_bytes(Some(ort));
    let mut completed_base = 0u64;

    let ort_final = paths.ort_library_path(ort);
    if file_matches_size(&ort_final, ort.expected_bytes)
        && verify_file_digest(&ort_final, ort.expected_bytes, ort.sha256).is_ok()
    {
        completed_base += ort.compressed_bytes;
    } else {
        download_ort_runtime(
            paths,
            ort,
            cancel,
            completed_base,
            total_bytes,
            &mut on_progress,
        )?;
        completed_base += ort.compressed_bytes;
    }

    for spec in PARAKEET_V3_FILES {
        if cancel.load(Ordering::Relaxed) {
            return Err("Download cancelled.".into());
        }
        let final_path = paths.model_file(spec.filename);
        if file_matches_size(&final_path, spec.expected_bytes)
            && verify_file_digest(&final_path, spec.expected_bytes, spec.sha256).is_ok()
        {
            completed_base += spec.expected_bytes;
            on_progress(VoiceDownloadProgress {
                stage: "downloading".into(),
                bytes_downloaded: completed_base,
                total_bytes,
                current_file: Some(spec.filename.to_owned()),
                message: None,
            });
            continue;
        }
        download_model_file(
            paths,
            *spec,
            cancel,
            completed_base,
            total_bytes,
            &mut on_progress,
        )?;
        completed_base += spec.expected_bytes;
    }

    on_progress(VoiceDownloadProgress {
        stage: "ready".into(),
        bytes_downloaded: total_bytes,
        total_bytes,
        current_file: None,
        message: None,
    });
    Ok(())
}

pub fn delete_all_artifacts(paths: &VoicePaths) -> io::Result<()> {
    if paths.model_dir().exists() {
        fs::remove_dir_all(paths.model_dir())?;
    }
    if paths.runtime_dir().exists() {
        fs::remove_dir_all(paths.runtime_dir())?;
    }
    if paths.temp_dir().exists() {
        fs::remove_dir_all(paths.temp_dir())?;
    }
    Ok(())
}

fn download_ort_runtime(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    cancel: &Arc<AtomicBool>,
    completed_base: u64,
    total_bytes: u64,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let deflate_part = paths
        .temp_dir()
        .join(format!("{}.deflate.part", ort.library_filename));
    let mut existing = fs::metadata(&deflate_part).map(|m| m.len()).unwrap_or(0);
    if existing > ort.compressed_bytes {
        let _ = fs::remove_file(&deflate_part);
        existing = 0;
    }

    if existing < ort.compressed_bytes {
        let range_start = ort.deflate_offset + existing;
        let range_end = ort.deflate_offset + ort.compressed_bytes - 1;
        let range_header = format!("bytes={range_start}-{range_end}");
        let response = open_allowlisted_stream(ort.archive_url, Some(&range_header))?;
        let status = response.status().as_u16();
        if status != 206 {
            return Err(format!(
                "ONNX Runtime server did not honor Range request (HTTP {status})."
            ));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&deflate_part)
            .map_err(|err| format!("Failed to open {}: {err}", deflate_part.display()))?;
        let mut reader = response.into_body().into_reader();
        copy_with_progress(
            &mut reader,
            &mut file,
            &CopyProgress {
                expected_remaining: ort.compressed_bytes - existing,
                cancel,
                progress_start: completed_base + existing,
                total_bytes,
                current_file: ort.library_filename,
            },
            on_progress,
        )?;
        file.sync_all()
            .map_err(|err| format!("Failed to flush ORT download: {err}"))?;
    }

    on_progress(VoiceDownloadProgress {
        stage: "verifying".into(),
        bytes_downloaded: completed_base + ort.compressed_bytes,
        total_bytes,
        current_file: Some(ort.library_filename.to_owned()),
        message: Some(format!("Extracting & verifying {}…", ort.library_filename)),
    });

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
        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&lib_part);
            return Err("Download cancelled.".into());
        }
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
    spec: ModelFileSpec,
    cancel: &Arc<AtomicBool>,
    completed_base: u64,
    total_bytes: u64,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let part_path = paths.temp_dir().join(format!("{}.part", spec.filename));
    let mut existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    if existing > spec.expected_bytes {
        let _ = fs::remove_file(&part_path);
        existing = 0;
    }

    if existing < spec.expected_bytes {
        let range = (existing > 0).then(|| format!("bytes={existing}-"));
        let response = open_allowlisted_stream(spec.url, range.as_deref())?;
        let status = response.status().as_u16();
        let (mut file, start_offset) = if status == 206 && existing > 0 {
            let f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part_path)
                .map_err(|err| format!("Failed to open {}: {err}", part_path.display()))?;
            (f, existing)
        } else if status == 200 {
            let f = File::create(&part_path)
                .map_err(|err| format!("Failed to create {}: {err}", part_path.display()))?;
            (f, 0)
        } else {
            return Err(format!(
                "Download failed for {} (HTTP {status}).",
                spec.filename
            ));
        };
        let mut reader = response.into_body().into_reader();
        copy_with_progress(
            &mut reader,
            &mut file,
            &CopyProgress {
                expected_remaining: spec.expected_bytes - start_offset,
                cancel,
                progress_start: completed_base + start_offset,
                total_bytes,
                current_file: spec.filename,
            },
            on_progress,
        )?;
        file.sync_all()
            .map_err(|err| format!("Failed to flush {}: {err}", spec.filename))?;
    }

    on_progress(VoiceDownloadProgress {
        stage: "verifying".into(),
        bytes_downloaded: completed_base + spec.expected_bytes,
        total_bytes,
        current_file: Some(spec.filename.to_owned()),
        message: Some(format!("Verifying {}…", spec.filename)),
    });

    if let Err(err) = verify_file_digest(&part_path, spec.expected_bytes, spec.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "Integrity check failed for {}: {err}",
            spec.filename
        ));
    }

    atomic_replace(&part_path, &paths.model_file(spec.filename))
}
