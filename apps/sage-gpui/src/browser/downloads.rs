//! Browser-level download manager state, host generation ownership, and snapshots (`BP-8`, `P1-1`, `P2-1`, `P2-2`).

mod helpers;
pub(super) use helpers::{
    admit_or_default_download_folder, cancel_in_browser, fail_download, register_child_frame,
    update_copy_progress,
};

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use sage_browser::{BrowsingHistory, DownloadRegistry, NavigationProvenance};
use sage_core::sync::lock;
use sage_workbench_store::{BrowserPreferences, PersistedDownload};

use super::cdp_pipe::CdpPipeBus;

pub(super) const HOST_DOWNLOAD_TAB_ID: &str = "browser-host";
pub(super) const IO_DEADLINE: Duration = Duration::from_secs(3);
const MAX_PENDING_TOASTS: usize = 16;
const MAX_RECENT_BEGINS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DownloadRowState {
    #[default]
    InProgress,
    AwaitingDangerousDecision,
    AwaitingSaveLocation,
    Completed,
    Canceled,
    Interrupted,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadRowSnapshot {
    pub id: u64,
    pub file_name: String,
    pub source_origin: String,
    pub state: DownloadRowState,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub saving: bool,
    pub dangerous: bool,
    pub retryable: bool,
    pub file_missing: bool,
    pub final_path: Option<PathBuf>,
    pub error: Option<String>,
}

#[derive(Default)]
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
    pub asks_where: bool,
    pub publishing: bool,
    pub persisted_db_id: Option<i64>,
    pub retryable: bool,
    pub file_missing: bool,
    pub error: Option<String>,
    pub last_progress_at: Option<Instant>,
}

fn is_active_entry(state: &str) -> bool {
    matches!(state, "choosingDestination" | "downloading")
}

fn registry_is_active(registry: &DownloadRegistry, id: u64) -> bool {
    registry
        .entries
        .get(&id)
        .is_some_and(|e| is_active_entry(e.state))
}

impl DownloadMeta {
    pub(super) fn is_held(&self) -> bool {
        self.awaiting_dangerous || self.awaiting_save_as
    }

    pub(super) fn clear_pending(&mut self) {
        self.awaiting_dangerous = false;
        self.awaiting_save_as = false;
        self.save_prompted = false;
        self.publishing = false;
        self.retryable = false;
    }

    pub(super) fn cancel(&mut self) -> PathBuf {
        self.cancel_flag.store(true, Ordering::Release);
        self.clear_pending();
        self.staging_path.clone()
    }

    pub(super) fn begin_publish(&mut self) {
        self.clear_pending();
        self.publishing = true;
        self.error = None;
        self.cancel_flag.store(false, Ordering::Release);
    }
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
    pub last_user_gestures: VecDeque<(String, Instant)>,
    pub frame_to_top: VecDeque<(String, String)>,
    pub recent_auto_starts: VecDeque<(String, Instant)>,
    pub links_to_save_as: VecDeque<(String, Instant)>,
}

pub(super) fn push_bounded<T>(q: &mut VecDeque<T>, max: usize, item: T) {
    if q.len() >= max {
        q.pop_front();
    }
    q.push_back(item);
}

impl DownloadsInner {
    pub(super) fn ensure_user_provenance(&mut self) {
        if !self.registry.is_agent(HOST_DOWNLOAD_TAB_ID) {
            self.registry
                .set_provenance(HOST_DOWNLOAD_TAB_ID, NavigationProvenance::User);
        }
    }

    /// Pushes a bounded toast notification (`P3-4`), dropping the oldest when at capacity.
    pub(super) fn push_toast_bounded(&mut self, msg: String, is_err: bool) {
        push_bounded(&mut self.pending_toasts, MAX_PENDING_TOASTS, (msg, is_err));
    }

    pub(super) fn resolve_gesture_tab_key<'a>(&'a self, frame_id: &'a str) -> &'a str {
        self.frame_to_top
            .iter()
            .rev()
            .find_map(|(child, top)| (child == frame_id).then_some(top.as_str()))
            .unwrap_or(frame_id)
    }

    pub(super) fn file_name(&self, id: u64) -> String {
        let entry = self.registry.entries.get(&id);
        entry.map_or_else(|| "download".to_owned(), |entry| entry.file_name.clone())
    }

    pub(super) fn asks_where(&self, id: u64) -> bool {
        self.ask_download || self.meta.get(&id).is_some_and(|meta| meta.asks_where)
    }

    pub(super) fn protected_staging_paths(&self) -> HashSet<PathBuf> {
        self.meta
            .iter()
            .filter(|&(&id, m)| {
                registry_is_active(&self.registry, id) || m.publishing || m.is_held() || m.retryable
            })
            .map(|(_, m)| m.staging_path.clone())
            .collect()
    }
    pub(super) fn register_child_frame_inner(&mut self, frame_id: &str, top_frame_id: &str) {
        if frame_id.is_empty() || top_frame_id.is_empty() || frame_id == top_frame_id {
            return;
        }
        self.frame_to_top.retain(|(c, _)| c != frame_id);
        let entry = (frame_id.to_owned(), top_frame_id.to_owned());
        push_bounded(&mut self.frame_to_top, 512, entry);
    }
}

#[derive(Default)]
pub(super) struct BrowserDownloadsManager {
    pub inner: Mutex<DownloadsInner>,
    revision: AtomicU64,
    begin_seq: AtomicU64,
    next_host_gen: AtomicU64,
}

static DOWNLOADS: OnceLock<BrowserDownloadsManager> = OnceLock::new();

pub(super) fn manager() -> &'static BrowserDownloadsManager {
    DOWNLOADS.get_or_init(BrowserDownloadsManager::default)
}

pub(super) fn lock_downloads() -> std::sync::MutexGuard<'static, DownloadsInner> {
    lock(&manager().inner)
}

pub(super) fn bump_revision() {
    manager().revision.fetch_add(1, Ordering::Release);
}

pub(super) fn note_download_began(frame_id: &str, url: &str) {
    let seq = manager().begin_seq.fetch_add(1, Ordering::AcqRel) + 1;
    push_bounded(
        &mut lock_downloads().recent_begins,
        MAX_RECENT_BEGINS,
        (seq, frame_id.to_owned(), url.to_owned()),
    );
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
    lock_downloads().recent_begins.iter().any(|(seq, fid, u)| {
        *seq > since_seq
            && (frame_id.is_some_and(|f| !f.is_empty() && f == fid)
                || (!nav_url.is_empty() && u == nav_url))
    })
}

pub(super) fn note_user_browser_gesture(tab_key: &str) {
    if tab_key.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut g = lock_downloads();
    g.last_user_gestures
        .retain(|(k, t)| k != tab_key && now.duration_since(*t) <= Duration::from_secs(3));
    push_bounded(&mut g.last_user_gestures, 32, (tab_key.to_owned(), now));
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
    !std::mem::replace(&mut g.persisted_hydrated, true)
}

pub(super) fn apply_hydrated_downloads(rows: Vec<(PersistedDownload, bool)>) {
    lock_downloads().persisted = rows;
    bump_revision();
}

pub(super) fn configure_download_staging(
    staging_dir: PathBuf,
    host_bus: Option<Weak<CdpPipeBus>>,
) -> u64 {
    let _ = std::fs::create_dir_all(&staging_dir);
    let host_gen = manager().next_host_gen.fetch_add(1, Ordering::AcqRel) + 1;
    let protected = {
        let mut g = lock_downloads();
        (g.host_gen, g.staging_dir, g.host_bus) = (host_gen, Some(staging_dir.clone()), host_bus);
        g.ensure_user_provenance();
        g.protected_staging_paths()
    };
    clean_staging_entries(&staging_dir, &protected);
    bump_revision();
    host_gen
}

/// Settles active/held downloads owned by `host_gen` without sweeping files that are still
/// publishing, retryable, or owned by another active host generation (`P2-2`, `P3-2`).
pub(super) fn cleanup_download_staging(host_gen: u64, staging_dir: &Path) {
    let (stale, sweep_dir, protected) = {
        let mut g = lock_downloads();
        let DownloadsInner { registry, meta, .. } = &mut *g;
        let mut stale = Vec::new();
        for (&id, m) in meta.iter_mut() {
            if m.host_gen != host_gen || m.publishing {
                continue;
            }
            let held = m.is_held();
            if held || registry_is_active(registry, id) {
                m.clear_pending();
                let reason = if held { "confirmed" } else { "finished" };
                m.error = Some(format!("Browser closed before download was {reason}."));
                stale.push(m.staging_path.clone());
                let _ = registry.settle(id, "interrupted");
            }
        }
        let current = g.host_gen == host_gen;
        if current {
            g.host_bus = None;
        }
        (
            stale,
            current.then(|| staging_dir.to_path_buf()),
            g.protected_staging_paths(),
        )
    };
    for p in stale.into_iter().filter(|p| !protected.contains(p)) {
        let _ = std::fs::remove_file(p);
    }
    if let Some(dir) = sweep_dir {
        clean_staging_entries(&dir, &protected);
    }
    bump_revision();
}

fn clean_staging_entries(dir: &Path, protected: &HashSet<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() && !protected.contains(&p) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

pub fn take_download_toasts() -> Vec<(String, bool)> {
    lock_downloads().pending_toasts.drain(..).collect()
}
pub fn has_active_downloads() -> bool {
    active_download_progress_pct().is_some() || lock_downloads().meta.values().any(|m| m.publishing)
}
pub(super) fn has_unseen_downloads() -> bool {
    lock_downloads().unseen_finished
}
pub(super) fn has_any_downloads() -> bool {
    let g = lock_downloads();
    !g.registry.entries.is_empty() || !g.persisted.is_empty()
}
pub(super) fn mark_downloads_seen() {
    if std::mem::take(&mut lock_downloads().unseen_finished) {
        bump_revision();
    }
}

/// Aggregate active download progress percentage (`0..=100`) for the toolbar progress ring (`P3-16`).
pub(super) fn active_download_progress_pct() -> Option<u8> {
    let g = lock_downloads();
    let (mut any, mut recv, mut total) = (false, 0u64, 0u64);
    for (id, e) in &g.registry.entries {
        if !g.meta.get(id).is_some_and(DownloadMeta::is_held) && is_active_entry(e.state) {
            any = true;
            recv = recv.saturating_add(e.received_bytes);
            total = total.saturating_add(e.total_bytes.unwrap_or(0));
        }
    }
    any.then(|| {
        recv.saturating_mul(100)
            .checked_div(total)
            .map_or(25, |p| p.min(100) as u8)
    })
}

pub(super) fn has_pending_download_side_effects() -> bool {
    let g = lock_downloads();
    !g.pending_toasts.is_empty()
        || (!g.save_as_dialog_open
            && g.meta
                .values()
                .any(|m| m.awaiting_save_as && !m.save_prompted))
}

fn row_state_for(entry_state: &str, m: Option<&DownloadMeta>) -> DownloadRowState {
    match m {
        Some(m) if m.awaiting_dangerous => DownloadRowState::AwaitingDangerousDecision,
        Some(m) if m.awaiting_save_as => DownloadRowState::AwaitingSaveLocation,
        Some(m) if m.publishing => DownloadRowState::InProgress,
        _ => match entry_state {
            "completed" => DownloadRowState::Completed,
            "canceled" => DownloadRowState::Canceled,
            "interrupted" => DownloadRowState::Interrupted,
            "error" => DownloadRowState::Error,
            _ => DownloadRowState::InProgress,
        },
    }
}

pub fn browser_downloads_snapshot() -> Vec<DownloadRowSnapshot> {
    let g = lock_downloads();
    let mut rows: Vec<DownloadRowSnapshot> = g
        .registry
        .entries
        .values()
        .map(|e| {
            let m = g.meta.get(&e.id);
            let state = row_state_for(e.state, m);
            DownloadRowSnapshot {
                id: e.id,
                file_name: e.file_name.clone(),
                source_origin: e.source.clone(),
                state,
                received_bytes: e.received_bytes,
                total_bytes: e.total_bytes,
                saving: m.is_some_and(|m| m.publishing),
                dangerous: m.is_some_and(|m| m.dangerous),
                retryable: state == DownloadRowState::Error && m.is_some_and(|m| m.retryable),
                file_missing: m.is_some_and(|m| m.file_missing),
                final_path: m.and_then(|m| m.final_path.clone()),
                error: m.and_then(|m| m.error.clone()).or_else(|| e.error.clone()),
            }
        })
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.id));
    let live: HashSet<PathBuf> = rows.iter().filter_map(|r| r.final_path.clone()).collect();
    for (p, missing) in &g.persisted {
        if live.contains(Path::new(&p.final_path)) {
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
            file_missing: *missing,
            final_path: Some(PathBuf::from(&p.final_path)),
            ..Default::default()
        });
    }
    rows
}
