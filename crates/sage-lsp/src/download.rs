use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::catalog::{
    ArchiveFormat, LspPaths, ServerId, archive_format_for_url, curated_release_asset,
    is_allowed_download_host, spec_for,
};
use crate::download_archive::extract_binary;
use crate::error::{LspError, Result};

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 512 * 1024;

fn dl_err(detail: impl Into<String>) -> LspError {
    LspError::DownloadFailed {
        detail: detail.into(),
    }
}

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
    let parsed = url::Url::parse(raw).map_err(|e| LspError::DisallowedUrl {
        reason: format!("invalid URL: {e}"),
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

pub fn parse_sha256_for_asset(text: &str, asset_name: &str) -> Option<String> {
    let is_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    for line in text.lines() {
        let trimmed = line.trim();
        if is_hex64(trimmed) {
            return Some(trimmed.to_ascii_lowercase());
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(hash), Some(file)) = (parts.next(), parts.next())
            && is_hex64(hash)
            && file.trim_start_matches('*').ends_with(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    if let Some(pos) = text.find(asset_name)
        && let Some(idx) = text[pos..text.len().min(pos + 2048)].find("sha256:")
        && let Some(cand) = text[pos + idx + 7..].get(..64)
        && is_hex64(cand)
    {
        return Some(cand.to_ascii_lowercase());
    }
    None
}

pub fn resolve_latest_github_release(
    server_id: ServerId,
    cancel: &Arc<AtomicBool>,
) -> Result<LspDownloadSpec> {
    let (repo, asset_name, _) = curated_release_asset(server_id)
        .ok_or_else(|| dl_err(format!("{} has no GitHub archive", server_id.id())))?;
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    let (_, final_url) =
        open_allowlisted_stream(&format!("https://github.com/{repo}/releases/latest"))?;
    let tag = final_url
        .split("/releases/tag/")
        .nth(1)
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty());
    let base = match tag {
        Some(t) => format!("https://github.com/{repo}/releases/download/{t}"),
        None => format!("https://github.com/{repo}/releases/latest/download"),
    };
    let asset_url = format!("{base}/{asset_name}");
    let mut candidates = vec![format!("{asset_url}.sha256")];
    if let Some(t) = tag {
        candidates.extend([
            format!("https://github.com/{repo}/releases/expanded_assets/{t}"),
            format!("{base}/sha256sums.txt"),
            format!("{base}/SHA256SUMS"),
        ]);
    }
    for cand in candidates {
        if let Ok(body) = read_allowlisted_text(&cand, cancel)
            && let Some(sha) = parse_sha256_for_asset(&body, &asset_name)
        {
            return Ok(LspDownloadSpec {
                server_id,
                binary_name: spec_for(server_id).binary_name.to_owned(),
                expected_sha256: sha,
                expected_bytes: None,
                archive: archive_format_for_url(&asset_url),
                url: asset_url,
            });
        }
    }
    Err(dl_err(format!(
        "No SHA-256 found for {asset_name}; enter URL and SHA-256 manually."
    )))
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
        Some(format!("Verifying {} SHA-256...", spec.binary_name)),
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
    let (response, _) = open_allowlisted_stream(&spec.url)?;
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
        let n = reader
            .read(&mut buf)
            .map_err(|e| dl_err(format!("network read error: {e}")))?;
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

fn open_allowlisted_stream(
    initial_url: &str,
) -> Result<(ureq::http::Response<ureq::Body>, String)> {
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
            .map_err(|e| dl_err(format!("request failed: {e}")))?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| dl_err("redirect missing Location header"))?;
            current = base
                .join(loc)
                .map_err(|e| dl_err(format!("invalid redirect URL: {e}")))?
                .to_string();
            continue;
        }
        return Ok((resp, current));
    }
    Err(dl_err("too many redirects during LSP download"))
}

fn read_allowlisted_text(url: &str, cancel: &Arc<AtomicBool>) -> Result<String> {
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    let (resp, _) = open_allowlisted_stream(url)?;
    if resp.status().as_u16() != 200 {
        return Err(dl_err(format!(
            "HTTP {} fetching {url}",
            resp.status().as_u16()
        )));
    }
    let mut buf = Vec::new();
    resp.into_body()
        .into_reader()
        .take(MAX_CHECKSUM_BYTES as u64)
        .read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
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
