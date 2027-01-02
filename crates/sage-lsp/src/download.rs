use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::catalog::ServerId;
use crate::catalog_paths::{LspPaths, final_bin_name, platform_tag, version_key_for_sha256};
use crate::download_archive::extract_binary;
pub use crate::download_github::{
    GitHubReleaseApiMatch, parse_github_release_api_json, parse_sha256_for_asset,
    resolve_latest_github_release,
};
use crate::download_http::{
    DOWNLOAD_OVERALL_TIMEOUT, Pieces, dl_err, open_allowlisted_stream_with_policy,
    validate_download_url_with_policy,
};
pub use crate::download_http::{
    LspDownloadPolicy, LspDownloadProgress, LspDownloadSpec, validate_download_url,
};
use crate::error::{LspError, Result};
pub use crate::install_cache::verify_sha256;
use crate::install_cache::{
    record_verified_install, resolve_verified_install, run_single_flight_install, sha256_file,
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn unique_temp_path(paths: &LspPaths, id: ServerId, suffix: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    paths
        .temp_dir()
        .join(format!("{}.{}.{seq}.{suffix}", id.id(), std::process::id()))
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
    on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    download_and_install_inner(
        spec,
        paths,
        LspDownloadPolicy::production(),
        cancel,
        on_progress,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn download_and_install_with_policy(
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    policy: LspDownloadPolicy,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    download_and_install_inner(spec, paths, policy, cancel, on_progress)
}

fn download_and_install_inner(
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    policy: LspDownloadPolicy,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    validate_download_url_with_policy(&spec.url, policy)?;
    if let Some(cached) = resolve_verified_install(paths, spec) {
        on_progress(LspDownloadProgress {
            stage: "ready".to_owned(),
            bytes_downloaded: 0,
            total_bytes: Some(0),
            message: None,
        });
        return Ok(cached);
    }

    let spec_owned = spec.clone();
    let paths_owned = paths.clone();
    run_single_flight_install(
        paths,
        spec,
        cancel,
        &mut on_progress,
        move |shared_cancel, emit| {
            if let Some(cached) = resolve_verified_install(&paths_owned, &spec_owned) {
                emit(LspDownloadProgress {
                    stage: "ready".to_owned(),
                    bytes_downloaded: 0,
                    total_bytes: Some(0),
                    message: None,
                });
                return Ok(cached);
            }
            prepare_dirs(&paths_owned, spec_owned.server_id)?;
            let download_part = TempFileGuard::new(unique_temp_path(
                &paths_owned,
                spec_owned.server_id,
                "download.part",
            ));
            stream_allowlisted_download(
                &spec_owned,
                download_part.path(),
                policy,
                &shared_cancel,
                emit,
            )?;
            verify_and_install_archive_dyn(
                download_part.path(),
                &spec_owned,
                &paths_owned,
                &shared_cancel,
                emit,
            )
        },
    )
}

pub fn verify_and_install_archive(
    archive_path: &Path,
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(LspDownloadProgress),
) -> Result<PathBuf> {
    verify_and_install_archive_dyn(archive_path, spec, paths, cancel, &mut on_progress)
}

fn verify_and_install_archive_dyn(
    archive_path: &Path,
    spec: &LspDownloadSpec,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(LspDownloadProgress),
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

    let mut bin_part = TempFileGuard::new(unique_temp_path(paths, spec.server_id, "bin.part"));
    on_progress(stage_progress(
        "extracting",
        spec,
        Some(format!("Installing {}...", spec.binary_name)),
    ));
    extract_binary(
        archive_path,
        bin_part.path(),
        &spec.binary_name,
        spec.archive,
        cancel,
    )?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(bin_part.path(), fs::Permissions::from_mode(0o755));
    }

    let (bin_bytes, bin_sha) = sha256_file(bin_part.path())?;
    let platform = platform_tag();
    let version = version_key_for_sha256(&spec.expected_sha256);
    let version_dir = paths.versioned_server_dir(spec.server_id, &platform, &version);
    ensure_plain_directory(&version_dir)?;

    let final_path = version_dir.join(final_bin_name(&spec.binary_name));
    atomic_replace(bin_part.path(), &final_path)?;
    bin_part.disarm();
    record_verified_install(paths, spec, bin_bytes, bin_sha)?;

    on_progress(stage_progress("ready", spec, None));
    Ok(final_path)
}

fn stream_allowlisted_download(
    spec: &LspDownloadSpec,
    part_path: &Path,
    policy: LspDownloadPolicy,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(LspDownloadProgress),
) -> Result<()> {
    let (response, _) =
        open_allowlisted_stream_with_policy(&spec.url, cancel, DOWNLOAD_OVERALL_TIMEOUT, policy)?;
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

    let body = response.into_body().into_reader();
    save_download_dyn(body, spec, part_path, content_len, cancel, on_progress)
}

pub fn save_download(
    body: impl Read + Send + 'static,
    spec: &LspDownloadSpec,
    part_path: &Path,
    total_bytes: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(LspDownloadProgress),
) -> Result<()> {
    save_download_dyn(body, spec, part_path, total_bytes, cancel, on_progress)
}

fn save_download_dyn(
    body: impl Read + Send + 'static,
    spec: &LspDownloadSpec,
    part_path: &Path,
    total_bytes: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(LspDownloadProgress),
) -> Result<()> {
    let started = Instant::now();
    let mut file = File::create(part_path)?;
    let pieces = Pieces::of(body)?;
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;

    while let Some(piece) = pieces.next(cancel)? {
        if started.elapsed() > DOWNLOAD_OVERALL_TIMEOUT {
            return Err(dl_err("download exceeded overall timeout"));
        }
        downloaded = downloaded.saturating_add(piece.len() as u64);
        if downloaded > MAX_DOWNLOAD_BYTES
            || spec.expected_bytes.is_some_and(|exp| downloaded > exp)
        {
            return Err(dl_err("download exceeded expected size limit"));
        }
        file.write_all(&piece)?;
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            on_progress(LspDownloadProgress {
                stage: "downloading".to_owned(),
                bytes_downloaded: downloaded,
                total_bytes,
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
