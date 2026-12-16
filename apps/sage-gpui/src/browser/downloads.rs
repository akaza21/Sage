//! Browser-level download manager state, host generation ownership, and snapshots (`BP-8`, `P1-1`, `P2-1`, `P2-2`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use sage_browser::{BrowsingHistory, DownloadRegistry, NavigationProvenance};
use sage_workbench_store::{BrowserPreferences, PersistedDownload};

use super::cdp_pipe::CdpPipeBus;

pub(super) const HOST_DOWNLOAD_TAB_ID: &str = "browser-host";
pub(super) const IO_DEADLINE: Duration = Duration::from_secs(3);
const MAX_PENDING_TOASTS: usize = 16;
const MAX_RECENT_BEGINS: usize = 16;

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
    pub retryable: bool,
    pub file_missing: bool,
    pub final_path: Option<PathBuf>,
    pub error: Option<String>,
}

pub(super) struct DownloadMeta {
    pub host_gen: u64,
    pub guid: String,
    pub staging_path: PathBuf,
    pub final_path: Option<PathBuf>,
    pub retry_save_as_dest: Option<PathBuf>,
    pub cancel_flag: Arc<AtomicBool>,
    pub dangerous: bool,
    pub awaiting_dangerous: bool,
    pub awaiting_save_as: bool,
    pub save_prompted: bool,
    pub publishing: bool,
    pub retryable: bool,
    pub file_missing: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct DownloadsInner {
    pub registry: DownloadRegistry,
    pub guid_to_id: HashMap<String, u64>,
    pub meta: HashMap<u64, DownloadMeta>,
    pub persisted: Vec<(PersistedDownload, bool)>,
    pub history_store: Option<BrowsingHistory>,
    pub persisted_hydrated: bool,
    pub host_gen: u64,
    pub staging_dir: Option<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub ask_download: bool,
    pub save_as_dialog_open: bool,
    pub unseen_finished: bool,
    pub host_bus: Option<Weak<CdpPipeBus>>,
    pub pending_toasts: VecDeque<(String, bool)>,
    pub recent_begins: VecDeque<(u64, String, String)>,
    pub last_user_gesture: Option<Instant>,
    pub recent_auto_starts: VecDeque<(String, Instant)>,
}

impl DownloadsInner {
    /// Pushes a bounded toast notification (`P3-4`), dropping the oldest when at capacity.
    pub(super) fn push_toast_bounded(&mut self, msg: String, is_err: bool) {
        if self.pending_toasts.len() >= MAX_PENDING_TOASTS {
            self.pending_toasts.pop_front();
        }
        self.pending_toasts.push_back((msg, is_err));
    }

    pub(super) fn protected_staging_paths(&self) -> HashSet<PathBuf> {
        self.meta
            .iter()
            .filter_map(|(id, m)| {
                let active = self
                    .registry
                    .entries
                    .get(id)
                    .is_some_and(|e| matches!(e.state, "choosingDestination" | "downloading"));
                (active
                    || m.publishing
                    || m.awaiting_dangerous
                    || m.awaiting_save_as
                    || m.retryable)
                    .then(|| m.staging_path.clone())
            })
            .collect()
    }
}

pub(super) struct BrowserDownloadsManager {
    pub inner: Mutex<DownloadsInner>,
    revision: AtomicU64,
    begin_seq: AtomicU64,
    next_host_gen: AtomicU64,
}

static DOWNLOADS: OnceLock<BrowserDownloadsManager> = OnceLock::new();

pub(super) fn manager() -> &'static BrowserDownloadsManager {
    DOWNLOADS.get_or_init(|| BrowserDownloadsManager {
        inner: Mutex::new(DownloadsInner::default()),
        revision: AtomicU64::new(0),
        begin_seq: AtomicU64::new(0),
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

pub(super) fn note_download_began(frame_id: &str, url: &str) {
    let seq = manager().begin_seq.fetch_add(1, Ordering::AcqRel) + 1;
    let mut g = lock_downloads();
    if g.recent_begins.len() >= MAX_RECENT_BEGINS {
        g.recent_begins.pop_front();
    }
    g.recent_begins
        .push_back((seq, frame_id.to_owned(), url.to_owned()));
}

pub(super) fn download_begin_seq() -> u64 {
    manager().begin_seq.load(Ordering::Acquire)
}

/// Returns `true` when a download began after `since_seq` matching `frame_id` or `nav_url` (`P3-9`).
pub(super) fn has_download_for_navigation(
    since_seq: u64,
    frame_id: Option<&str>,
    nav_url: &str,
) -> bool {
    let g = lock_downloads();
    g.recent_begins.iter().any(|(seq, fid, url)| {
        *seq > since_seq
            && ((frame_id.is_some_and(|f| !f.is_empty() && f == fid))
                || (!nav_url.is_empty() && !url.is_empty() && url == nav_url))
    })
}

pub(super) fn note_user_browser_gesture() {
    lock_downloads().last_user_gesture = Some(Instant::now());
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

/// Binds `browsing-history.db` for persisted downloads (`S3`/`KK14`) and returns `true` if initial
/// off-thread hydration should run.
pub(super) fn bind_downloads_history(history: BrowsingHistory) -> bool {
    let mut g = lock_downloads();
    g.history_store = Some(history);
    if g.persisted_hydrated {
        false
    } else {
        g.persisted_hydrated = true;
        true
    }
}

pub(super) fn apply_hydrated_downloads(rows: Vec<(PersistedDownload, bool)>) {
    let mut g = lock_downloads();
    g.persisted = rows;
    drop(g);
    bump_revision();
}

pub(super) fn configure_download_staging(
    staging_dir: PathBuf,
    host_bus: Option<Weak<CdpPipeBus>>,
) -> u64 {
    let _ = std::fs::create_dir_all(&staging_dir);
    let host_gen = manager().next_host_gen.fetch_add(1, Ordering::AcqRel);
    let protected = {
        let mut g = lock_downloads();
        g.host_gen = host_gen;
        g.staging_dir = Some(staging_dir.clone());
        g.host_bus = host_bus;
        if !g.registry.is_agent(HOST_DOWNLOAD_TAB_ID) {
            g.registry
                .set_provenance(HOST_DOWNLOAD_TAB_ID, NavigationProvenance::User);
        }
        g.protected_staging_paths()
    };
    clean_staging_entries(&staging_dir, &protected);
    bump_revision();
    host_gen
}

/// Settles active/held downloads owned by `host_gen` without sweeping files that are still
/// publishing, retryable, or owned by another active host generation (`P2-2`, `P3-2`).
pub(super) fn cleanup_download_staging(host_gen: u64, staging_dir: &Path) {
    let (paths_to_remove, sweep_dir, protected) = {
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
                if meta.publishing {
                    continue;
                }
                if meta.awaiting_dangerous || meta.awaiting_save_as {
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.save_prompted = false;
                    meta.error = Some("Browser closed before download was confirmed.".to_owned());
                    stale_paths.push(meta.staging_path.clone());
                    let _ = g.registry.settle(id, "interrupted");
                } else if is_active_entry {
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
        let protected = g.protected_staging_paths();
        (
            stale_paths,
            is_current_host.then(|| staging_dir.to_path_buf()),
            protected,
        )
    };
    for p in paths_to_remove {
        if !protected.contains(&p) {
            let _ = std::fs::remove_file(p);
        }
    }
    if let Some(dir) = sweep_dir {
        clean_staging_entries(&dir, &protected);
    }
    bump_revision();
}

fn clean_staging_entries(dir: &Path, protected: &HashSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && !protected.contains(&path) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn take_download_toasts() -> Vec<(String, bool)> {
    lock_downloads().pending_toasts.drain(..).collect()
}

pub fn has_download_entries() -> bool {
    let g = lock_downloads();
    !g.registry.entries.is_empty() || !g.persisted.is_empty()
}

pub fn has_active_downloads() -> bool {
    active_download_progress_pct().is_some() || lock_downloads().meta.values().any(|m| m.publishing)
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
            } else if meta.is_some_and(|m| m.publishing) {
                DownloadRowState::InProgress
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
                retryable: state == DownloadRowState::Error && meta.is_some_and(|m| m.retryable),
                file_missing: meta.is_some_and(|m| m.file_missing),
                final_path: meta.and_then(|m| m.final_path.clone()),
                error: meta
                    .and_then(|m| m.error.clone())
                    .or_else(|| entry.error.clone()),
            }
        })
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.id));
    let live_paths: HashSet<String> = rows
        .iter()
        .filter_map(|r| {
            r.final_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .collect();
    for (p, missing) in &g.persisted {
        if live_paths.contains(&p.final_path) {
            continue;
        }
        rows.push(DownloadRowSnapshot {
            id: (1u64 << 62) | (p.id.max(0) as u64),
            file_name: p.file_name.clone(),
            source_origin: p.source_origin.clone(),
            state: DownloadRowState::Completed,
            received_bytes: p.total_bytes,
            total_bytes: Some(p.total_bytes),
            dangerous: p.dangerous,
            retryable: false,
            file_missing: *missing,
            final_path: Some(PathBuf::from(&p.final_path)),
            error: None,
        });
    }
    rows
}

/// Marks a download failed while keeping its staged source file intact so the user can Retry (`P2-1`, `P3-3`).
pub(super) fn fail_download(g: &mut DownloadsInner, id: u64, msg: impl Into<String>) {
    let msg = msg.into();
    if let Some(meta) = g.meta.get_mut(&id) {
        meta.awaiting_dangerous = false;
        meta.awaiting_save_as = false;
        meta.save_prompted = false;
        meta.publishing = false;
        meta.retryable = true;
        meta.error = Some(msg.clone());
    }
    g.push_toast_bounded(msg, true);
    let _ = g.registry.settle(id, "error");
}
