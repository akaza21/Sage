//! Browser-level download manager state, staging, and file placement (`BP-8`, `d10`).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, Weak};
use std::time::Duration;

use sage_browser::{
    DownloadDeadline, DownloadRegistry, admit_download_folder_before, default_downloads_dir,
    sanitize_file_name, unique_destination_before,
};
use sage_workbench_store::BrowserPreferences;

use super::cdp_pipe::CdpPipeBus;

pub(super) const HOST_DOWNLOAD_TAB_ID: &str = "browser-host";
pub(super) const IO_DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadRowState {
    InProgress,
    AwaitingDangerousDecision,
    AwaitingSaveLocation,
    Completed,
    Canceled,
    Interrupted,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadRowSnapshot {
    pub id: u64,
    pub file_name: String,
    pub source_origin: String,
    pub state: DownloadRowState,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub dangerous: bool,
    pub final_path: Option<PathBuf>,
    pub error: Option<String>,
}

pub(super) struct DownloadMeta {
    pub guid: String,
    pub staging_path: PathBuf,
    pub final_path: Option<PathBuf>,
    pub dangerous: bool,
    pub awaiting_dangerous: bool,
    pub awaiting_save_as: bool,
    pub save_prompted: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct DownloadsInner {
    pub registry: DownloadRegistry,
    pub guid_to_id: HashMap<String, u64>,
    pub meta: HashMap<u64, DownloadMeta>,
    pub staging_dir: Option<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub ask_download: bool,
    pub host_bus: Option<Weak<CdpPipeBus>>,
    pub pending_toasts: VecDeque<(String, bool)>,
}

pub(super) struct BrowserDownloadsManager {
    pub inner: Mutex<DownloadsInner>,
    revision: AtomicU64,
}

static DOWNLOADS: OnceLock<BrowserDownloadsManager> = OnceLock::new();

pub(super) fn manager() -> &'static BrowserDownloadsManager {
    DOWNLOADS.get_or_init(|| BrowserDownloadsManager {
        inner: Mutex::new(DownloadsInner::default()),
        revision: AtomicU64::new(0),
    })
}

pub(super) fn bump_revision() {
    manager().revision.fetch_add(1, Ordering::Release);
}

pub(super) fn downloads_revision() -> u64 {
    manager().revision.load(Ordering::Acquire)
}

pub fn sync_download_preferences(prefs: &BrowserPreferences) {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.download_dir = prefs.download_dir.as_deref().map(PathBuf::from);
    g.ask_download = prefs.ask_download;
    bump_revision();
}

pub(super) fn configure_download_staging(staging_dir: PathBuf, host_bus: Option<Weak<CdpPipeBus>>) {
    let _ = std::fs::create_dir_all(&staging_dir);
    clean_staging_entries(&staging_dir);
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.staging_dir = Some(staging_dir);
    g.host_bus = host_bus;
    bump_revision();
}

pub(super) fn cleanup_download_staging(staging_dir: &Path) {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if g.staging_dir.as_deref() == Some(staging_dir) {
        g.host_bus = None;
    }
    drop(g);
    clean_staging_entries(staging_dir);
}

fn clean_staging_entries(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn take_download_toasts() -> Vec<(String, bool)> {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.pending_toasts.drain(..).collect()
}

pub fn has_download_entries() -> bool {
    !manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .registry
        .entries
        .is_empty()
}

pub fn has_active_downloads() -> bool {
    let g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.registry.entries.iter().any(|(id, entry)| {
        let awaiting = g
            .meta
            .get(id)
            .is_some_and(|m| m.awaiting_dangerous || m.awaiting_save_as);
        !awaiting && matches!(entry.state, "choosingDestination" | "downloading")
    })
}

pub fn browser_downloads_snapshot() -> Vec<DownloadRowSnapshot> {
    let g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rows: Vec<DownloadRowSnapshot> = g
        .registry
        .entries
        .values()
        .map(|entry| {
            let meta = g.meta.get(&entry.id);
            let state = if meta.is_some_and(|m| m.awaiting_dangerous) {
                DownloadRowState::AwaitingDangerousDecision
            } else if meta.is_some_and(|m| m.awaiting_save_as) {
                DownloadRowState::AwaitingSaveLocation
            } else {
                match entry.state {
                    "completed" => DownloadRowState::Completed,
                    "canceled" => DownloadRowState::Canceled,
                    "interrupted" => DownloadRowState::Interrupted,
                    "error" => DownloadRowState::Error,
                    _ => DownloadRowState::InProgress,
                }
            };
            DownloadRowSnapshot {
                id: entry.id,
                file_name: entry.file_name.clone(),
                source_origin: entry.source.clone(),
                state,
                received_bytes: entry.received_bytes,
                total_bytes: entry.total_bytes,
                dangerous: meta.is_some_and(|m| m.dangerous),
                final_path: meta.and_then(|m| m.final_path.clone()),
                error: meta
                    .and_then(|m| m.error.clone())
                    .or_else(|| entry.error.clone()),
            }
        })
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.id));
    rows
}

pub(super) fn resolve_admitted_folder(configured: Option<&Path>) -> Option<PathBuf> {
    let deadline = DownloadDeadline::after(IO_DEADLINE);
    if let Some(dir) = configured {
        return admit_download_folder_before(dir, deadline);
    }
    let default_dir = default_downloads_dir()?;
    let _ = std::fs::create_dir_all(&default_dir);
    admit_download_folder_before(&default_dir, deadline)
}

pub(super) fn move_staged_file(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.exists() {
        return Err("Staged download file is missing.".to_owned());
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(src, dst).map_err(|e| format!("Could not save file: {e}"))?;
            let _ = std::fs::remove_file(src);
            Ok(())
        }
    }
}

pub(super) fn finalize_into_default_folder(g: &mut DownloadsInner, id: u64) {
    let configured = g.download_dir.clone();
    let Some(folder) = resolve_admitted_folder(configured.as_deref()) else {
        fail_download(g, id, "Download folder is unavailable or not allowed.");
        return;
    };
    let file_name = g
        .registry
        .entries
        .get(&id)
        .map(|e| sanitize_file_name(&e.file_name))
        .unwrap_or_else(|| "download".to_owned());
    let Some(staging_path) = g.meta.get(&id).map(|m| m.staging_path.clone()) else {
        return;
    };
    let deadline = DownloadDeadline::after(IO_DEADLINE);
    let Some(placeholder) = unique_destination_before(&folder, &file_name, |_| false, deadline)
    else {
        fail_download(g, id, "Could not allocate a unique download filename.");
        return;
    };
    let final_path = {
        #[cfg(windows)]
        {
            match placeholder.retire() {
                Some(path) => path,
                None => {
                    fail_download(g, id, "Could not prepare download destination.");
                    return;
                }
            }
        }
        #[cfg(not(windows))]
        {
            let path = placeholder.path.clone();
            drop(placeholder);
            let _ = std::fs::remove_file(&path);
            path
        }
    };
    match move_staged_file(&staging_path, &final_path) {
        Ok(()) => {
            let final_name = final_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&file_name)
                .to_owned();
            if let Some(entry) = g.registry.entries.get_mut(&id) {
                entry.file_name = final_name;
            }
            if let Some(meta) = g.meta.get_mut(&id) {
                meta.final_path = Some(final_path.clone());
                meta.awaiting_dangerous = false;
                meta.awaiting_save_as = false;
                meta.error = None;
            }
            g.registry.destinations.insert(id, final_path);
            let _ = g.registry.settle(id, "completed");
        }
        Err(err) => fail_download(g, id, err),
    }
}

pub(super) fn fail_download(g: &mut DownloadsInner, id: u64, msg: impl Into<String>) {
    let msg = msg.into();
    if let Some(meta) = g.meta.get_mut(&id) {
        let _ = std::fs::remove_file(&meta.staging_path);
        meta.awaiting_dangerous = false;
        meta.awaiting_save_as = false;
        meta.error = Some(msg.clone());
    }
    g.pending_toasts.push_back((msg, true));
    let _ = g.registry.settle(id, "error");
}
