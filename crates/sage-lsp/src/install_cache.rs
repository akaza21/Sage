//! Versioned LSP install cache verification and waiter-safe single-flight coordinator (#1442).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::catalog::ServerId;
use crate::catalog_paths::{
    InstallReceipt, LspPaths, VERSION_RECEIPT_FILE, final_bin_name, platform_tag,
    prune_stale_versions, version_key_for_sha256, write_active_receipt,
};
use crate::download_http::{LspDownloadProgress, LspDownloadSpec};
use crate::error::{LspError, Result};

const CANCEL_POLL: Duration = Duration::from_millis(40);

pub(crate) fn sha256_file(path: &Path) -> Result<(u64, String)> {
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
    let hex = hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut out, &b| {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
            out
        });
    Ok((total, hex))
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

/// Checks if the exact `(server_id, platform, expected_sha256)` installation is already
/// present and SHA-256-verified on disk. Removes a tampered/corrupt entry in that version
/// directory without touching unrelated installs.
pub(crate) fn resolve_verified_install(
    paths: &LspPaths,
    spec: &LspDownloadSpec,
) -> Option<PathBuf> {
    let platform = platform_tag();
    let version_key = version_key_for_sha256(&spec.expected_sha256);
    let ver_dir = paths.versioned_server_dir(spec.server_id, &platform, &version_key);
    if !ver_dir.exists() {
        return None;
    }
    let expected_bin = final_bin_name(&spec.binary_name);
    let receipt_path = ver_dir.join(VERSION_RECEIPT_FILE);
    let verified = fs::read(&receipt_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<InstallReceipt>(&bytes).ok())
        .filter(|receipt| {
            receipt.server_id == spec.server_id.id()
                && receipt.platform == platform
                && receipt.version_key == version_key
                && receipt.binary_name == expected_bin
                && receipt
                    .archive_sha256
                    .eq_ignore_ascii_case(&spec.expected_sha256)
        })
        .and_then(|receipt| {
            let bin_path = ver_dir.join(&receipt.binary_name);
            verify_sha256(
                &bin_path,
                Some(receipt.binary_bytes),
                &receipt.binary_sha256,
            )
            .ok()
            .map(|()| (bin_path, receipt))
        });

    if let Some((bin_path, receipt)) = verified {
        let _ = write_active_receipt(paths, spec.server_id, &receipt);
        return Some(bin_path);
    }

    // Fail closed on corrupt/stale partial version directory; leave other versions intact.
    let _ = fs::remove_dir_all(&ver_dir);
    None
}

pub(crate) fn record_verified_install(
    paths: &LspPaths,
    spec: &LspDownloadSpec,
    binary_bytes: u64,
    binary_sha256: String,
) -> Result<PathBuf> {
    let platform = platform_tag();
    let version_key = version_key_for_sha256(&spec.expected_sha256);
    let binary_name = final_bin_name(&spec.binary_name);
    let ver_dir = paths.versioned_server_dir(spec.server_id, &platform, &version_key);
    let receipt = InstallReceipt {
        server_id: spec.server_id.id().to_owned(),
        platform: platform.clone(),
        version_key: version_key.clone(),
        archive_sha256: spec.expected_sha256.to_ascii_lowercase(),
        binary_sha256,
        binary_bytes,
        binary_name: binary_name.clone(),
    };
    let encoded = serde_json::to_vec_pretty(&receipt)?;
    fs::write(ver_dir.join(VERSION_RECEIPT_FILE), &encoded)?;
    write_active_receipt(paths, spec.server_id, &receipt)?;
    prune_stale_versions(paths, spec.server_id, &platform, &version_key);
    Ok(ver_dir.join(binary_name))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InstallKey {
    root: PathBuf,
    server_id: ServerId,
    platform: String,
    sha256: String,
}

#[derive(Clone)]
enum CloneableError {
    DisallowedUrl(String),
    Cancelled,
    Failed(String),
    SizeMismatch { expected: u64, actual: u64 },
    DigestMismatch { expected: String, actual: String },
}

impl CloneableError {
    fn from_lsp_error(err: LspError) -> Self {
        match err {
            LspError::DisallowedUrl { reason } => Self::DisallowedUrl(reason),
            LspError::DownloadCancelled => Self::Cancelled,
            LspError::SizeMismatch { expected, actual } => Self::SizeMismatch { expected, actual },
            LspError::DigestMismatch { expected, actual } => {
                Self::DigestMismatch { expected, actual }
            }
            other => Self::Failed(other.to_string()),
        }
    }

    fn into_lsp_error(self) -> LspError {
        match self {
            Self::DisallowedUrl(reason) => LspError::DisallowedUrl { reason },
            Self::Cancelled => LspError::DownloadCancelled,
            Self::Failed(detail) => LspError::DownloadFailed { detail },
            Self::SizeMismatch { expected, actual } => LspError::SizeMismatch { expected, actual },
            Self::DigestMismatch { expected, actual } => {
                LspError::DigestMismatch { expected, actual }
            }
        }
    }
}

#[derive(Default)]
struct InstallState {
    latest_progress: Option<LspDownloadProgress>,
    progress_seq: u64,
    result: Option<std::result::Result<PathBuf, CloneableError>>,
}

struct InFlightInstall {
    waiters: AtomicUsize,
    shared_cancel: Arc<AtomicBool>,
    state: Mutex<InstallState>,
    condvar: Condvar,
}

impl InFlightInstall {
    fn new() -> Self {
        Self {
            waiters: AtomicUsize::new(1),
            shared_cancel: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(InstallState::default()),
            condvar: Condvar::new(),
        }
    }

    fn publish_progress(&self, progress: LspDownloadProgress) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.latest_progress = Some(progress);
        st.progress_seq = st.progress_seq.wrapping_add(1);
        self.condvar.notify_all();
    }

    fn finish(&self, outcome: std::result::Result<PathBuf, CloneableError>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.result.is_none() {
            st.result = Some(outcome);
        }
        self.condvar.notify_all();
    }
}

fn registry() -> &'static Mutex<HashMap<InstallKey, Arc<InFlightInstall>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<InstallKey, Arc<InFlightInstall>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

struct WaiterGuard {
    entry: Arc<InFlightInstall>,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let prev = self.entry.waiters.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            let st = self.entry.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.result.is_none() {
                self.entry.shared_cancel.store(true, Ordering::Release);
            }
        }
    }
}

struct LeaderCleanup {
    key: InstallKey,
    entry: Arc<InFlightInstall>,
    completed: bool,
}

impl Drop for LeaderCleanup {
    fn drop(&mut self) {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if map
            .get(&self.key)
            .is_some_and(|cur| Arc::ptr_eq(cur, &self.entry))
        {
            map.remove(&self.key);
        }
        drop(map);
        if !self.completed {
            self.entry.finish(Err(CloneableError::Failed(
                "LSP install worker terminated unexpectedly".to_owned(),
            )));
        }
    }
}

fn canonical_root(root: &Path) -> PathBuf {
    fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

/// Deduplicates concurrent installations for `(root, server_id, platform, expected_sha256)`.
/// Canceling one waiter detaches only that caller; the underlying download/extraction aborts
/// only once the last active waiter cancels.
pub(crate) fn run_single_flight_install<F>(
    paths: &LspPaths,
    spec: &LspDownloadSpec,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut impl FnMut(LspDownloadProgress),
    work: F,
) -> Result<PathBuf>
where
    F: FnOnce(Arc<AtomicBool>, &mut dyn FnMut(LspDownloadProgress)) -> Result<PathBuf>
        + Send
        + 'static,
{
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }

    let key = InstallKey {
        root: canonical_root(paths.root()),
        server_id: spec.server_id,
        platform: platform_tag(),
        sha256: spec.expected_sha256.to_ascii_lowercase(),
    };

    let (entry, is_leader) = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            let st = existing.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.result.is_none() && !existing.shared_cancel.load(Ordering::Acquire) {
                existing.waiters.fetch_add(1, Ordering::AcqRel);
                let cloned = Arc::clone(existing);
                drop(st);
                (cloned, false)
            } else {
                drop(st);
                let fresh = Arc::new(InFlightInstall::new());
                map.insert(key.clone(), Arc::clone(&fresh));
                (fresh, true)
            }
        } else {
            let fresh = Arc::new(InFlightInstall::new());
            map.insert(key.clone(), Arc::clone(&fresh));
            (fresh, true)
        }
    };

    let _waiter = WaiterGuard {
        entry: Arc::clone(&entry),
    };

    if is_leader {
        let worker_entry = Arc::clone(&entry);
        let worker_key = key.clone();
        let spawn = std::thread::Builder::new()
            .name("sage-lsp-install".to_owned())
            .spawn(move || {
                let mut cleanup = LeaderCleanup {
                    key: worker_key,
                    entry: Arc::clone(&worker_entry),
                    completed: false,
                };
                let shared_cancel = Arc::clone(&worker_entry.shared_cancel);
                let mut emit = |progress: LspDownloadProgress| {
                    worker_entry.publish_progress(progress);
                };
                let outcome =
                    work(shared_cancel, &mut emit).map_err(CloneableError::from_lsp_error);
                {
                    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
                    if map
                        .get(&cleanup.key)
                        .is_some_and(|cur| Arc::ptr_eq(cur, &worker_entry))
                    {
                        map.remove(&cleanup.key);
                    }
                }
                worker_entry.finish(outcome);
                cleanup.completed = true;
            });
        if let Err(err) = spawn {
            let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
            if map.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, &entry)) {
                map.remove(&key);
            }
            drop(map);
            let msg = format!("failed to spawn LSP install worker: {err}");
            entry.finish(Err(CloneableError::Failed(msg.clone())));
            return Err(LspError::DownloadFailed { detail: msg });
        }
    }

    let mut seen_seq = 0u64;
    loop {
        let st = entry.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.progress_seq != seen_seq {
            seen_seq = st.progress_seq;
            let progress = st.latest_progress.clone();
            drop(st);
            if let Some(progress) = progress {
                on_progress(progress);
            }
            continue;
        }
        if let Some(outcome) = st.result.clone() {
            return outcome.map_err(CloneableError::into_lsp_error);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        let (next_st, _) = entry
            .condvar
            .wait_timeout(st, CANCEL_POLL)
            .unwrap_or_else(|e| e.into_inner());
        drop(next_st);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn active_install_count() -> usize {
    registry().lock().unwrap_or_else(|e| e.into_inner()).len()
}

#[cfg(any(test, feature = "test-support"))]
pub fn active_install_count_for_root(root: &Path) -> usize {
    let target = canonical_root(root);
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .filter(|key| key.root == target)
        .count()
}
