//! Browser-level download manager state, host generation ownership, and snapshots (`BP-8`, `P1-1`, `P2-1`, `P2-2`).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, Weak};
use std::time::Duration;

use sage_browser::{DownloadRegistry, NavigationProvenance};
use sage_workbench_store::BrowserPreferences;

use super::cdp_pipe::CdpPipeBus;

pub(super) const HOST_DOWNLOAD_TAB_ID: &str = "browser-host";
pub(super) const IO_DEADLINE: Duration = Duration::from_secs(3);
const MAX_PENDING_TOASTS: usize = 16;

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
    pub host_gen: u64,
    pub guid: String,
    pub staging_path: PathBuf,
    pub final_path: Option<PathBuf>,
    pub dangerous: bool,
    pub awaiting_dangerous: bool,
    pub awaiting_save_as: bool,
    pub save_prompted: bool,
    pub publishing: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct DownloadsInner {
    pub registry: DownloadRegistry,
    pub guid_to_id: HashMap<String, u64>,
    pub meta: HashMap<u64, DownloadMeta>,
    pub host_gen: u64,
    pub staging_dir: Option<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub ask_download: bool,
    pub save_as_dialog_open: bool,
    pub unseen_finished: bool,
    pub host_bus: Option<Weak<CdpPipeBus>>,
    pub pending_toasts: VecDeque<(String, bool)>,
}

impl DownloadsInner {
    /// Pushes a bounded toast notification (`P3-4`), dropping the oldest when at capacity.
    pub(super) fn push_toast_bounded(&mut self, msg: String, is_err: bool) {
        if self.pending_toasts.len() >= MAX_PENDING_TOASTS {
            self.pending_toasts.pop_front();
        }
        self.pending_toasts.push_back((msg, is_err));
    }
}

pub(super) struct BrowserDownloadsManager {
    pub inner: Mutex<DownloadsInner>,
    revision: AtomicU64,
    begin_count: AtomicU64,
    next_host_gen: AtomicU64,
}

static DOWNLOADS: OnceLock<BrowserDownloadsManager> = OnceLock::new();

pub(super) fn manager() -> &'static BrowserDownloadsManager {
    DOWNLOADS.get_or_init(|| BrowserDownloadsManager {
        inner: Mutex::new(DownloadsInner::default()),
        revision: AtomicU64::new(0),
        begin_count: AtomicU64::new(0),
        next_host_gen: AtomicU64::new(1),
    })
}

pub(super) fn lock_downloads() -> std::sync::MutexGuard<'static, DownloadsInner> {
    manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn bump_revision() {
    manager().revision.fetch_add(1, Ordering::Release);
}

pub(super) fn note_download_began() {
    manager().begin_count.fetch_add(1, Ordering::AcqRel);
}

pub(super) fn download_begin_count() -> u64 {
    manager().begin_count.load(Ordering::Acquire)
}

pub(super) fn downloads_revision() -> u64 {
    manager().revision.load(Ordering::Acquire)
}

pub fn sync_download_preferences(prefs: &BrowserPreferences) {
    let mut g = lock_downloads();
    g.download_dir = prefs.download_dir.as_deref().map(PathBuf::from);
    g.ask_download = prefs.ask_download;
    bump_revision();
}

pub(super) fn configure_download_staging(
    staging_dir: PathBuf,
    host_bus: Option<Weak<CdpPipeBus>>,
) -> u64 {
    let _ = std::fs::create_dir_all(&staging_dir);
    clean_staging_entries(&staging_dir);
    let host_gen = manager().next_host_gen.fetch_add(1, Ordering::AcqRel);
    let mut g = lock_downloads();
    g.host_gen = host_gen;
    g.staging_dir = Some(staging_dir);
    g.host_bus = host_bus;
    if !g.registry.is_agent(HOST_DOWNLOAD_TAB_ID) {
        g.registry
            .set_provenance(HOST_DOWNLOAD_TAB_ID, NavigationProvenance::User);
    }
    drop(g);
    bump_revision();
    host_gen
}

/// Configures a download host generation and staging folder for deterministic session tests (`P2-2`, `P3-7`).
pub fn configure_download_host_for_session(staging_dir: PathBuf) -> u64 {
    configure_download_staging(staging_dir, None)
}

/// Settles all active/held downloads owned by `host_gen` and sweeps staging ONLY if `host_gen` is
/// still the active host generation (`P2-2`), so a late `Drop` of an older host never wipes a new
/// host's bus or staged files.
pub(super) fn cleanup_download_staging(host_gen: u64, staging_dir: &Path) {
    let (paths_to_remove, sweep_dir) = {
        let mut g = lock_downloads();
        let mut stale_paths = Vec::new();
        let owned_ids: Vec<u64> = g
            .meta
            .iter()
            .filter_map(|(&id, m)| (m.host_gen == host_gen).then_some(id))
            .collect();
        for id in owned_ids {
            let is_active_entry = g
                .registry
                .entries
                .get(&id)
                .is_some_and(|e| matches!(e.state, "choosingDestination" | "downloading"));
            if let Some(meta) = g.meta.get_mut(&id) {
                if meta.awaiting_dangerous || meta.awaiting_save_as {
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.save_prompted = false;
                    meta.error = Some("Browser closed before download was confirmed.".to_owned());
                    stale_paths.push(meta.staging_path.clone());
                    let _ = g.registry.settle(id, "interrupted");
                } else if is_active_entry && !meta.publishing {
                    meta.error = Some("Browser closed before download finished.".to_owned());
                    stale_paths.push(meta.staging_path.clone());
                    let _ = g.registry.settle(id, "interrupted");
                }
            }
        }
        let is_current_host = g.host_gen == host_gen;
        if is_current_host {
            g.host_bus = None;
        }
        (
            stale_paths,
            is_current_host.then(|| staging_dir.to_path_buf()),
        )
    };
    for p in paths_to_remove {
        let _ = std::fs::remove_file(p);
    }
    if let Some(dir) = sweep_dir {
        clean_staging_entries(&dir);
    }
    bump_revision();
}

/// Public teardown helper matching `configure_download_host_for_session` (`P2-2`).
pub fn teardown_download_host_for_session(host_gen: u64, staging_dir: &Path) {
    cleanup_download_staging(host_gen, staging_dir);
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
    lock_downloads().pending_toasts.drain(..).collect()
}

pub fn has_download_entries() -> bool {
    !lock_downloads().registry.entries.is_empty()
}

pub fn has_active_downloads() -> bool {
    let g = lock_downloads();
    g.registry.entries.iter().any(|(id, entry)| {
        let awaiting = g
            .meta
            .get(id)
            .is_some_and(|m| m.awaiting_dangerous || m.awaiting_save_as);
        !awaiting && matches!(entry.state, "choosingDestination" | "downloading")
    })
}

pub(super) fn has_unseen_downloads() -> bool {
    lock_downloads().unseen_finished
}

pub(super) fn mark_downloads_seen() {
    let mut g = lock_downloads();
    if g.unseen_finished {
        g.unseen_finished = false;
        drop(g);
        bump_revision();
    }
}

/// Aggregate active download progress percentage (`0..=100`) for the toolbar progress ring (`P3-16`).
pub(super) fn active_download_progress_pct() -> Option<u8> {
    let g = lock_downloads();
    let mut active_any = false;
    let mut received: u64 = 0;
    let mut total: u64 = 0;
    for (id, entry) in &g.registry.entries {
        let awaiting = g
            .meta
            .get(id)
            .is_some_and(|m| m.awaiting_dangerous || m.awaiting_save_as);
        if !awaiting && matches!(entry.state, "choosingDestination" | "downloading") {
            active_any = true;
            received = received.saturating_add(entry.received_bytes);
            if let Some(t) = entry.total_bytes {
                total = total.saturating_add(t);
            }
        }
    }
    if !active_any {
        return None;
    }
    Some(
        received
            .saturating_mul(100)
            .checked_div(total)
            .map_or(25, |p| p.min(100) as u8),
    )
}

pub(super) fn has_pending_download_side_effects() -> bool {
    let g = lock_downloads();
    !g.pending_toasts.is_empty()
        || (!g.save_as_dialog_open
            && g.meta
                .values()
                .any(|m| m.awaiting_save_as && !m.save_prompted))
}

pub fn browser_downloads_snapshot() -> Vec<DownloadRowSnapshot> {
    let g = lock_downloads();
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

pub(super) fn fail_download(
    g: &mut DownloadsInner,
    id: u64,
    msg: impl Into<String>,
) -> Option<PathBuf> {
    let msg = msg.into();
    let stale = g.meta.get_mut(&id).map(|meta| {
        meta.awaiting_dangerous = false;
        meta.awaiting_save_as = false;
        meta.save_prompted = false;
        meta.publishing = false;
        meta.error = Some(msg.clone());
        meta.staging_path.clone()
    });
    g.push_toast_bounded(msg, true);
    let _ = g.registry.settle(id, "error");
    stale
}
