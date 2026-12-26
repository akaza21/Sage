//! Resumable, SHA-256-verified downloader for Parakeet TDT v3 weights and ONNX Runtime.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};

pub use crate::download_http::VoiceDownloadProgress;
use crate::download_http::{
    Transfer, atomic_replace, ensure_plain_directory, open_allowlisted_stream,
};
use crate::error::VoiceError;
use crate::manifest::{
    ModelFileSpec, NUGET_ORT_URL, OrtRuntimeSpec, PARAKEET_V3_FILES, VoicePaths, file_bytes,
    file_matches_size, model_bytes, verify_file_digest,
};

pub fn download_all_artifacts(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    cancel: &AtomicBool,
    on_progress: impl FnMut(VoiceDownloadProgress),
) -> Result<(), VoiceError> {
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.model_dir())?;
    ensure_plain_directory(&paths.runtime_dir())?;
    ensure_plain_directory(&paths.temp_dir())?;

    let mut transfer = Transfer {
        cancel,
        finished: 0,
        total_bytes: model_bytes() + ort.compressed_bytes,
        on_progress,
    };
    if !is_installed(&paths.ort_library_path(ort), ort.expected_bytes, ort.sha256) {
        download_ort_runtime(paths, ort, &mut transfer)?;
    }
    transfer.finished += ort.compressed_bytes;

    for spec in PARAKEET_V3_FILES {
        transfer.check_cancelled()?;
        let final_path = paths.model_file(spec.filename);
        if is_installed(&final_path, spec.expected_bytes, spec.sha256) {
            transfer.report(
                "downloading",
                spec.expected_bytes,
                Some(spec.filename),
                None,
            );
        } else {
            download_model_file(paths, spec, &mut transfer)?;
        }
        transfer.finished += spec.expected_bytes;
    }

    transfer.report("ready", 0, None, None);
    Ok(())
}

pub fn delete_all_artifacts(paths: &VoicePaths) -> io::Result<()> {
    for dir in [paths.model_dir(), paths.runtime_dir(), paths.temp_dir()] {
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
    }
    Ok(())
}

fn is_installed(path: &Path, expected_bytes: u64, sha256: &str) -> bool {
    file_matches_size(path, expected_bytes)
        && verify_file_digest(path, expected_bytes, sha256).is_ok()
}

fn resumable_bytes(part: &Path, expected_bytes: u64) -> u64 {
    let existing = file_bytes(part);
    if existing > expected_bytes {
        let _ = fs::remove_file(part);
        return 0;
    }
    existing
}

fn open_to_append(part: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(part)
        .map_err(|err| format!("Failed to open {}: {err}", part.display()))
}

fn create(part: &Path) -> Result<File, String> {
    File::create(part).map_err(|err| format!("Failed to create {}: {err}", part.display()))
}

fn download_ort_runtime(
    paths: &VoicePaths,
    ort: OrtRuntimeSpec,
    transfer: &mut Transfer<'_, impl FnMut(VoiceDownloadProgress)>,
) -> Result<(), VoiceError> {
    let library = ort.library_filename;
    let deflate_part = paths.temp_dir().join(format!("{library}.deflate.part"));
    let existing = resumable_bytes(&deflate_part, ort.compressed_bytes);
    if existing < ort.compressed_bytes {
        let range = format!(
            "bytes={}-{}",
            ort.deflate_offset + existing,
            ort.deflate_offset + ort.compressed_bytes - 1
        );
        let response = open_allowlisted_stream(NUGET_ORT_URL, Some(&range))?;
        let status = response.status().as_u16();
        if status != 206 {
            return Err(VoiceError::DownloadFailed(format!(
                "ONNX Runtime server did not honor Range request (HTTP {status})."
            )));
        }
        let mut file = open_to_append(&deflate_part)?;
        transfer.copy(
            &mut response.into_body().into_reader(),
            &mut file,
            existing..ort.compressed_bytes,
            library,
        )?;
        file.sync_all()
            .map_err(|err| format!("Failed to flush ORT download: {err}"))?;
    }

    transfer.report(
        "verifying",
        ort.compressed_bytes,
        Some(library),
        Some(format!("Extracting & verifying {library}…")),
    );

    let lib_part = paths.temp_dir().join(format!("{library}.part"));
    let raw_file =
        File::open(&deflate_part).map_err(|err| format!("Failed to open ORT stream: {err}"))?;
    let mut decoder = DeflateDecoder::new(raw_file);
    let mut out_file = create(&lib_part)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut extracted = 0u64;
    loop {
        if let Err(cancelled) = transfer.check_cancelled() {
            let _ = fs::remove_file(&lib_part);
            return Err(cancelled);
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
            return Err(VoiceError::DownloadFailed(
                "Decompressed ONNX Runtime exceeded expected size.".into(),
            ));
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

    let actual_sha = format!("{:x}", hasher.finalize());
    if extracted != ort.expected_bytes || !actual_sha.eq_ignore_ascii_case(ort.sha256) {
        let _ = fs::remove_file(&lib_part);
        let _ = fs::remove_file(&deflate_part);
        return Err(VoiceError::DownloadFailed(format!(
            "ONNX Runtime integrity check failed (bytes {extracted}/{}, sha256 {actual_sha}).",
            ort.expected_bytes
        )));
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
    spec: &ModelFileSpec,
    transfer: &mut Transfer<'_, impl FnMut(VoiceDownloadProgress)>,
) -> Result<(), VoiceError> {
    let filename = spec.filename;
    let part_path = paths.temp_dir().join(format!("{filename}.part"));
    let existing = resumable_bytes(&part_path, spec.expected_bytes);
    if existing < spec.expected_bytes {
        let range = (existing > 0).then(|| format!("bytes={existing}-"));
        let response = open_allowlisted_stream(&spec.url(), range.as_deref())?;
        let (mut file, start) = match response.status().as_u16() {
            206 if existing > 0 => (open_to_append(&part_path)?, existing),
            200 => (create(&part_path)?, 0),
            status => {
                return Err(VoiceError::DownloadFailed(format!(
                    "Download failed for {filename} (HTTP {status})."
                )));
            }
        };
        transfer.copy(
            &mut response.into_body().into_reader(),
            &mut file,
            start..spec.expected_bytes,
            filename,
        )?;
        file.sync_all()
            .map_err(|err| format!("Failed to flush {filename}: {err}"))?;
    }

    transfer.report(
        "verifying",
        spec.expected_bytes,
        Some(filename),
        Some(format!("Verifying {filename}…")),
    );
    if let Err(err) = verify_file_digest(&part_path, spec.expected_bytes, spec.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(VoiceError::DownloadFailed(format!(
            "Integrity check failed for {filename}: {err}"
        )));
    }
    Ok(atomic_replace(&part_path, &paths.model_file(filename))?)
}
