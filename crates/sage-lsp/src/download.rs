use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::catalog::{ArchiveFormat, LspPaths, ServerId, is_allowed_download_host};
use crate::download_archive::extract_binary;
use crate::error::{LspError, Result};

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDownloadSpec {
    pub server_id: ServerId,
    pub url: String,
    pub binary_name: String,
    pub expected_sha256: String,
    pub expected_bytes: Option<u64>,
    pub archive: ArchiveFormat,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LspDownloadProgress {
    pub stage: String,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub message: Option<String>,
}

pub fn validate_download_url(raw: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(raw).map_err(|err| LspError::DisallowedUrl {
        reason: format!("invalid URL: {err}"),
    })?;
    if parsed.scheme() != "https" {
        return Err(LspError::DisallowedUrl {
            reason: format!("non-HTTPS scheme '{}' rejected", parsed.scheme()),
        });
    }
    let host = parsed.host_str().ok_or_else(|| LspError::DisallowedUrl {
        reason: "URL missing host".to_owned(),
    })?;
    if !is_allowed_download_host(host) {
        return Err(LspError::DisallowedUrl {
            reason: format!("host '{host}' is not in the LSP download allowlist"),
        });
    }
    Ok(parsed)
}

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

pub fn download_and_install(
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    validate_download_url(&spec.url)?;
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.server_dir(spec.server_id))?;
    ensure_plain_directory(&paths.temp_dir())?;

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
    ensure_plain_directory(paths.root())?;
    ensure_plain_directory(&paths.server_dir(spec.server_id))?;
    ensure_plain_directory(&paths.temp_dir())?;

    on_progress(LspDownloadProgress {
        stage: "verifying".to_owned(),
        bytes_downloaded: spec.expected_bytes.unwrap_or(0),
        total_bytes: spec.expected_bytes,
        message: Some(format!("Verifying {} SHA-256...", spec.binary_name)),
    });

    verify_sha256(archive_path, spec.expected_bytes, &spec.expected_sha256)?;

    let bin_part = paths
        .temp_dir()
        .join(format!("{}.bin.part", spec.server_id.id()));
    let _ = fs::remove_file(&bin_part);

    on_progress(LspDownloadProgress {
        stage: "extracting".to_owned(),
        bytes_downloaded: spec.expected_bytes.unwrap_or(0),
        total_bytes: spec.expected_bytes,
        message: Some(format!("Installing {}...", spec.binary_name)),
    });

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

    on_progress(LspDownloadProgress {
        stage: "ready".to_owned(),
        bytes_downloaded: spec.expected_bytes.unwrap_or(0),
        total_bytes: spec.expected_bytes,
        message: None,
    });
    Ok(final_path)
}

fn stream_allowlisted_download(
    spec: &LspDownloadSpec,
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut impl FnMut(LspDownloadProgress),
) -> Result<()> {
    let response = open_allowlisted_stream(&spec.url)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(LspError::DownloadFailed {
            detail: format!("HTTP {status} downloading {}", spec.server_id.id()),
        });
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
        let n = reader
            .read(&mut buf)
            .map_err(|err| LspError::DownloadFailed {
                detail: format!("network read error: {err}"),
            })?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_DOWNLOAD_BYTES
            || spec.expected_bytes.is_some_and(|exp| downloaded > exp)
        {
            return Err(LspError::DownloadFailed {
                detail: "download exceeded expected size limit".to_owned(),
            });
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

fn open_allowlisted_stream(initial_url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut current = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let base = validate_download_url(&current)?;
        let resp = agent
            .get(&current)
            .header("User-Agent", "Sage-LSP/1.0")
            .call()
            .map_err(|err| LspError::DownloadFailed {
                detail: format!("request failed: {err}"),
            })?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| LspError::DownloadFailed {
                    detail: "redirect missing Location header".to_owned(),
                })?;
            let resolved = base
                .join(location)
                .map_err(|err| LspError::DownloadFailed {
                    detail: format!("invalid redirect URL: {err}"),
                })?;
            current = resolved.to_string();
            continue;
        }
        return Ok(resp);
    }
    Err(LspError::DownloadFailed {
        detail: "too many redirects during LSP download".to_owned(),
    })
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
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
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
