//! Bounded update download, SHA-256 verification, staging, and install receipt reconciliation.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest as _, Sha256};

use super::archive::{MAX_UPDATE_BYTES, copy_bounded, extract_archive};
use super::feed::open_validated_stream;
use super::{
    OfferLocation, PlatformAsset, ReleaseOffer, StagedHelper, StagedUpdate, UpdateError, hex_lower,
    now_epoch_ms, sha256_file, short_hash, verify_sha256,
};

const COPY_BUF_BYTES: usize = 64 * 1024;
const DOWNLOAD_OVERALL_TIMEOUT: Duration = Duration::from_secs(1800);
static STAGE_ATTEMPT_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn stage_update(
    profile_dir: &Path,
    offer: &ReleaseOffer,
    asset: PlatformAsset,
    allow_loopback_http: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<StagedUpdate, UpdateError> {
    let updates_root = profile_dir.join("updates");
    let staged_root = updates_root.join("staged");
    ensure_plain_dir(&updates_root)?;
    ensure_plain_dir(&staged_root)?;

    let attempt = STAGE_ATTEMPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let staged_dir = staged_root.join(format!(
        "{}-{}-{}-{attempt}",
        short_hash(&offer.expected_sha256),
        std::process::id(),
        now_epoch_ms()
    ));
    if fs::symlink_metadata(&staged_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::Io(
            "refusing symlinked staging directory".into(),
        ));
    }
    fs::create_dir_all(&staged_dir)?;

    let res = stage_into_dir(
        &staged_dir,
        offer,
        asset,
        allow_loopback_http,
        cancel,
        on_progress,
    );
    if res.is_err() {
        let _ = fs::remove_dir_all(&staged_dir);
    }
    res
}

fn stage_into_dir(
    staged_dir: &Path,
    offer: &ReleaseOffer,
    asset: PlatformAsset,
    allow_loopback_http: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<StagedUpdate, UpdateError> {
    let binary_name = asset.binary_name();
    let staged_binary = staged_dir.join(binary_name);
    match &offer.location {
        OfferLocation::RemoteUrl(url) => {
            let archive_path = staged_dir.join(asset.archive_name());
            download_verified_file(
                url,
                &archive_path,
                &offer.expected_sha256,
                offer.expected_bytes,
                allow_loopback_http,
                cancel,
                on_progress,
            )?;
            extract_archive(
                &archive_path,
                staged_dir,
                binary_name,
                asset.is_zip(),
                cancel,
            )?;
            let _ = fs::remove_file(&archive_path);
        }
        OfferLocation::LocalArchive(archive_path) => {
            let actual = sha256_file(archive_path)?;
            verify_sha256(&offer.expected_sha256, &actual)?;
            let size = fs::metadata(archive_path)?.len();
            on_progress(size, Some(size));
            extract_archive(
                archive_path,
                staged_dir,
                binary_name,
                asset.is_zip(),
                cancel,
            )?;
        }
        OfferLocation::LocalBinary(src_bin) => {
            copy_and_verify(
                File::open(src_bin)?,
                &staged_binary,
                &offer.expected_sha256,
                offer.expected_bytes,
                cancel,
                on_progress,
            )?;
            if let Some(parent) = src_bin.parent() {
                copy_sibling_helpers(parent, staged_dir, cancel)?;
            }
        }
    }

    if !staged_binary.is_file() {
        return Err(UpdateError::InvalidArchive(format!(
            "package did not contain {binary_name}"
        )));
    }
    mark_executable(&staged_binary)?;
    let mut helper_binaries = Vec::new();
    for entry in fs::read_dir(staged_dir)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("sage-host-") && path.is_file() {
            mark_executable(&path)?;
            let sha256 = sha256_file(&path)?;
            helper_binaries.push(StagedHelper { path, sha256 });
        }
    }
    helper_binaries.sort_by(|a, b| a.path.cmp(&b.path));
    let binary_sha256 = sha256_file(&staged_binary)?;
    Ok(StagedUpdate {
        version: offer.version.clone(),
        label: offer.label.clone(),
        staged_dir: staged_dir.to_path_buf(),
        staged_binary,
        binary_sha256,
        helper_binaries,
    })
}

fn copy_sibling_helpers(
    src_dir: &Path,
    staged_dir: &Path,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    let Ok(entries) = fs::read_dir(src_dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("sage-host-")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            copy_bounded(File::open(&path)?, &staged_dir.join(name), cancel)?;
        }
    }
    Ok(())
}

fn download_verified_file(
    url: &str,
    dest: &Path,
    expected_sha256: &str,
    expected_bytes: Option<u64>,
    allow_loopback_http: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), UpdateError> {
    let (resp, _) =
        open_validated_stream(url, allow_loopback_http, cancel, DOWNLOAD_OVERALL_TIMEOUT)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(UpdateError::Network(format!(
            "HTTP {status} downloading update"
        )));
    }
    let total = expected_bytes.or_else(|| {
        resp.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
    });
    copy_and_verify(
        resp.into_body().into_reader(),
        dest,
        expected_sha256,
        total,
        cancel,
        on_progress,
    )
}

fn copy_and_verify(
    mut reader: impl io::Read,
    dest: &Path,
    expected_sha256: &str,
    total: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), UpdateError> {
    let mut out = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; COPY_BUF_BYTES];
    let (mut written, mut last_reported) = (0u64, 0u64);
    loop {
        if cancel.load(Ordering::Acquire) {
            drop(out);
            let _ = fs::remove_file(dest);
            return Err(UpdateError::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > MAX_UPDATE_BYTES {
            drop(out);
            let _ = fs::remove_file(dest);
            return Err(UpdateError::InvalidArchive(
                "update exceeded 256 MiB safety cap".to_owned(),
            ));
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        if written.saturating_sub(last_reported) >= 256 * 1024 {
            last_reported = written;
            on_progress(written, total);
        }
    }
    out.sync_all()?;
    on_progress(written, total.or(Some(written)));
    let actual = hex_lower(&hasher.finalize());
    if let Err(err) = verify_sha256(expected_sha256, &actual) {
        let _ = fs::remove_file(dest);
        return Err(err);
    }
    Ok(())
}

pub use super::receipt::{
    prune_stale_staged_dirs, read_install_receipt, reconcile_startup_install_receipt,
    verify_staged_update, write_install_receipt,
};

fn ensure_plain_dir(dir: &Path) -> Result<(), UpdateError> {
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::Io(format!(
            "refusing symlinked directory {}",
            dir.display()
        )));
    }
    fs::create_dir_all(dir)?;
    Ok(())
}

fn mark_executable(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
