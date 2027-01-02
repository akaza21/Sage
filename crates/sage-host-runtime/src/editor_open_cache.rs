//! Bounded host-side clean-stat cache for conditional editor opens (`#1402`).
//!
//! Supplies a [`TrustedStatHint`] to `sage_editor::open_document_if_changed` only
//! when an active complete workspace watcher confirms no intervening file notice,
//! resync, or lag occurred and the file's mtime is safely outside the coarse-mtime
//! race window. Whenever any invariant is unmet, the caller falls back to single-open
//! content hashing while still returning compact `EditorUnchanged` / `EditorDeleted`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sage_domain::editor::{DocumentVersion, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskFileStat, TrustedStatHint};
use sage_repo_state::{FilesOnDisk, RepoStateService};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::TryRecvError;

const MAX_ENTRIES: usize = 128;
/// Guard against same-second / coarse-mtime in-place overwrites (FAT/exFAT/ext4).
const COARSE_MTIME_SAFETY_NS: u128 = 2_000_000_000;

#[derive(Debug, Clone)]
pub(crate) struct OwnedTrustedHint {
    pub(crate) stat: DiskFileStat,
    pub(crate) version: DocumentVersion,
    pub(crate) line_ending: String,
    pub(crate) encoding: TextEncoding,
}

impl OwnedTrustedHint {
    pub(crate) fn as_hint(&self) -> TrustedStatHint<'_> {
        TrustedStatHint {
            stat: self.stat,
            version: &self.version,
            line_ending: &self.line_ending,
            encoding: self.encoding,
        }
    }
}

#[derive(Debug, Clone)]
struct CacheEntry {
    root_path: PathBuf,
    stat: DiskFileStat,
    version: DocumentVersion,
    line_ending: String,
    encoding: TextEncoding,
    cached_at_unix_ns: u128,
    last_used: u64,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<(String, ResourceRef), CacheEntry>,
    clock: u64,
    file_events: Option<broadcast::Receiver<FilesOnDisk>>,
    watch_channel_closed: bool,
}

impl CacheState {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn drain_file_notices(&mut self, invalidations: &AtomicU64) {
        let Some(rx) = self.file_events.as_mut() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(batch) => {
                    let before = self.entries.len();
                    for (changed_path, _) in &batch.files {
                        if changed_path == &batch.root {
                            self.entries
                                .retain(|_, entry| entry.root_path != batch.root);
                            continue;
                        }
                        if let Ok(rel) = changed_path.strip_prefix(&batch.root) {
                            let rel_str = normalize_rel(rel);
                            self.entries.retain(|(_, res), entry| {
                                !(entry.root_path == batch.root && res.relative_path == rel_str)
                            });
                        } else {
                            self.entries
                                .retain(|_, entry| entry.root_path != batch.root);
                        }
                    }
                    let dropped = before.saturating_sub(self.entries.len()) as u64;
                    if dropped > 0 {
                        invalidations.fetch_add(dropped, Ordering::Relaxed);
                    }
                }
                Err(TryRecvError::Lagged(_)) => {
                    let dropped = self.entries.len() as u64;
                    self.entries.clear();
                    if dropped > 0 {
                        invalidations.fetch_add(dropped, Ordering::Relaxed);
                    }
                }
                Err(TryRecvError::Closed) => {
                    let dropped = self.entries.len() as u64;
                    self.entries.clear();
                    self.watch_channel_closed = true;
                    if dropped > 0 {
                        invalidations.fetch_add(dropped, Ordering::Relaxed);
                    }
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn evict_lru_if_full(&mut self) {
        while self.entries.len() >= MAX_ENTRIES {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
    }
}

fn normalize_rel(rel: &Path) -> String {
    rel.iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn now_unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[derive(Default)]
pub(crate) struct EditorOpenCache {
    state: Mutex<CacheState>,
    trusted_hits: AtomicU64,
    invalidations: AtomicU64,
}

impl EditorOpenCache {
    pub(crate) fn with_file_events(file_events: broadcast::Receiver<FilesOnDisk>) -> Self {
        Self {
            state: Mutex::new(CacheState {
                file_events: Some(file_events),
                ..CacheState::default()
            }),
            trusted_hits: AtomicU64::new(0),
            invalidations: AtomicU64::new(0),
        }
    }

    pub(crate) fn lookup_trusted(
        &self,
        repo_state: &RepoStateService,
        project_id: &str,
        resource: &ResourceRef,
        workspace_root: &Path,
        known_version: &DocumentVersion,
    ) -> Option<OwnedTrustedHint> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.drain_file_notices(&self.invalidations);

        if state.watch_channel_closed || !repo_state.is_watching_complete(project_id) {
            state.entries.retain(|(pid, _), _| pid != project_id);
            return None;
        }

        let tick = state.next_tick();
        let entry = state
            .entries
            .get_mut(&(project_id.to_owned(), resource.clone()))?;
        if entry.root_path != workspace_root
            || entry.version.fingerprint != known_version.fingerprint
            || entry.version.byte_len != known_version.byte_len
        {
            return None;
        }
        let mtime_ns = entry.stat.modified_nanos?;
        if mtime_ns.saturating_add(COARSE_MTIME_SAFETY_NS) > entry.cached_at_unix_ns {
            return None;
        }
        entry.last_used = tick;
        self.trusted_hits.fetch_add(1, Ordering::Relaxed);
        Some(OwnedTrustedHint {
            stat: entry.stat,
            version: entry.version.clone(),
            line_ending: entry.line_ending.clone(),
            encoding: entry.encoding,
        })
    }
}

pub(crate) struct CleanStatRecord<'a> {
    pub(crate) project_id: &'a str,
    pub(crate) resource: &'a ResourceRef,
    pub(crate) workspace_root: &'a Path,
    pub(crate) stat: DiskFileStat,
    pub(crate) version: DocumentVersion,
    pub(crate) line_ending: String,
    pub(crate) encoding: TextEncoding,
}

impl EditorOpenCache {
    pub(crate) fn record_clean(&self, repo_state: &RepoStateService, record: CleanStatRecord<'_>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.drain_file_notices(&self.invalidations);
        if state.watch_channel_closed || !repo_state.is_watching_complete(record.project_id) {
            return;
        }
        let key = (record.project_id.to_owned(), record.resource.clone());
        if !state.entries.contains_key(&key) {
            state.evict_lru_if_full();
        }
        let last_used = state.next_tick();
        state.entries.insert(
            key,
            CacheEntry {
                root_path: record.workspace_root.to_path_buf(),
                stat: record.stat,
                version: record.version,
                line_ending: record.line_ending,
                encoding: record.encoding,
                cached_at_unix_ns: now_unix_nanos(),
                last_used,
            },
        );
    }

    pub(crate) fn invalidate_resource(&self, project_id: &str, resource: &ResourceRef) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state
            .entries
            .remove(&(project_id.to_owned(), resource.clone()))
            .is_some()
        {
            self.invalidations.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let dropped = state.entries.len() as u64;
        state.entries.clear();
        if dropped > 0 {
            self.invalidations.fetch_add(dropped, Ordering::Relaxed);
        }
    }

    pub(crate) fn stats(&self) -> (u64, u64, usize) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (
            self.trusted_hits.load(Ordering::Relaxed),
            self.invalidations.load(Ordering::Relaxed),
            state.entries.len(),
        )
    }
}
