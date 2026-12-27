use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::catalog::{LspPaths, ServerId};
use crate::download_archive::extract_binary;
pub use crate::download_github::{
    GitHubReleaseApiMatch, parse_github_release_api_json, parse_sha256_for_asset,
    resolve_latest_github_release,
};
use crate::download_http::{DOWNLOAD_OVERALL_TIMEOUT, dl_err, open_allowlisted_stream};
pub use crate::download_http::{LspDownloadProgress, LspDownloadSpec, validate_download_url};
use crate::error::{LspError, Result};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

pub fn verify_sha256(
    path: &Path,
    expected_bytes: Option<u64>,
    expected_sha256: &str,
) -> Result<()> {
    let (actual_bytes, actual_sha) = sha256_file(path)?;
    if let Some(expected) = expected_bytes
        && actual_bytes != expected
    {
        return Err(LspError::SizeMismatch {
            expected,
            actual: actual_bytes,
        });
    }
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(LspError::DigestMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_sha,
        });
    }
    Ok(())
}

fn stage_progress(stage: &str, spec: &LspDownloadSpec, msg: Option<String>) -> LspDownloadProgress {
    LspDownloadProgress {
        stage: stage.to_owned(),
        bytes_downloaded: spec.expected_bytes.unwrap_or(0),
        total_bytes: spec.expected_bytes,
        message: msg,
    }
}

fn prepare_dirs(paths: &LspPaths, id: ServerId) -> Result<()> {
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.server_dir(id))?;
    ensure_plain_directory(&paths.temp_dir())
}

pub fn download_and_install(
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    validate_download_url(&spec.url)?;
    prepare_dirs(paths, spec.server_id)?;

    let download_part = paths
        .temp_dir()
        .join(format!("{}.download.part", spec.server_id.id()));
    let _ = fs::remove_file(&download_part);

    let res = stream_allowlisted_download(spec, &download_part, cancel, &mut on_progress);
    if let Err(err) = res {
        let _ = fs::remove_file(&download_part);
        return Err(err);
    }

    let install_res =
        verify_and_install_archive(&download_part, spec, paths, cancel, &mut on_progress);
    let _ = fs::remove_file(&download_part);
    install_res
}

pub fn verify_and_install_archive(
    archive_path: &Path,
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    prepare_dirs(paths, spec.server_id)?;
    on_progress(stage_progress(
        "verifying",
        spec,
        Some(format!("Checking {} SHA-256...", spec.binary_name)),
    ));
    verify_sha256(archive_path, spec.expected_bytes, &spec.expected_sha256)?;

    let bin_part = paths
        .temp_dir()
        .join(format!("{}.bin.part", spec.server_id.id()));
    let _ = fs::remove_file(&bin_part);

    on_progress(stage_progress(
        "extracting",
        spec,
        Some(format!("Installing {}...", spec.binary_name)),
    ));
    extract_binary(
        archive_path,
        &bin_part,
        &spec.binary_name,
        spec.archive,
        cancel,
    )?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&bin_part, fs::Permissions::from_mode(0o755));
    }

    let final_path = paths
        .server_dir(spec.server_id)
        .join(final_bin_name(&spec.binary_name));
    atomic_replace(&bin_part, &final_path)?;

    on_progress(stage_progress("ready", spec, None));
    Ok(final_path)
}

fn stream_allowlisted_download(
    spec: &LspDownloadSpec,
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut impl FnMut(LspDownloadProgress),
) -> Result<()> {
    let started = Instant::now();
    let (response, _) = open_allowlisted_stream(&spec.url, cancel, DOWNLOAD_OVERALL_TIMEOUT)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(dl_err(format!(
            "HTTP {status} downloading {}",
            spec.server_id.id()
        )));
    }
    let content_len = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or(spec.expected_bytes);

    let mut file = File::create(part_path)?;
    let mut reader = response.into_body().into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        if started.elapsed() > DOWNLOAD_OVERALL_TIMEOUT {
            return Err(dl_err("download exceeded overall timeout"));
        }
        let n = reader.read(&mut buf).map_err(|e| {
            if cancel.load(Ordering::Acquire) {
                LspError::DownloadCancelled
            } else {
                dl_err(format!("network read error: {e}"))
            }
        })?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_DOWNLOAD_BYTES
            || spec.expected_bytes.is_some_and(|exp| downloaded > exp)
        {
            return Err(dl_err("download exceeded expected size limit"));
        }
        file.write_all(&buf[..n])?;
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            on_progress(LspDownloadProgress {
                stage: "downloading".to_owned(),
                bytes_downloaded: downloaded,
                total_bytes: content_len,
                message: None,
            });
        }
    }
    file.sync_all()?;
    Ok(())
}

fn ensure_plain_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(LspError::DownloadFailed {
            detail: format!("refusing symlink or non-directory: {}", path.display()),
        });
    }
    Ok(())
}

fn atomic_replace(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        ensure_plain_directory(parent)?;
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    if let Err(err) = fs::rename(src, dst) {
        let _ = fs::remove_file(src);
        return Err(LspError::Io(err));
    }
    Ok(())
}

fn sha256_file(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hex_lower(&hasher.finalize())))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, &b| {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
            out
        })
}

fn final_bin_name(binary_name: &str) -> String {
    #[cfg(windows)]
    {
        if binary_name.ends_with(".exe") {
            binary_name.to_owned()
        } else {
            format!("{binary_name}.exe")
        }
    }
    #[cfg(not(windows))]
    {
        binary_name.to_owned()
    }
}
