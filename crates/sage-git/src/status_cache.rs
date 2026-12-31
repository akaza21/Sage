use sage_core::sync::lock;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fs::File,
    hash::{Hash, Hasher},
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, UNIX_EPOCH},
};

use sage_domain::repository::FileChange;

use crate::{
    branches::LocalBranchList,
    change_stamp::{change_stamp, git_dirs},
    history::RecentCommitList,
    in_progress::InProgress,
    remotes::RemoteList,
    status::StatusCounts,
};

const MAX_CACHED_REPOS: usize = 32;
const SLOW_STATUS_THRESHOLD: Duration = Duration::from_millis(150);
const STAMP_MOVE_REFRESH_THRESHOLD: Duration = Duration::from_millis(50);
const INDEX_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);
/// The refresh locks the index, which makes another program's Git command fail, so it waits until
/// the repository has not changed for this long.
const INDEX_REFRESH_QUIET: Duration = Duration::from_secs(3);
pub(crate) const INDEX_REFRESH: [&str; 4] = [
    "status",
    "--porcelain",
    "--no-renames",
    "--untracked-files=no",
];
const LOCKED_INDEX_REFRESH: [&str; 3] = ["update-index", "-q", "--refresh"];
const CHECKSUM_BYTES: usize = 20;

#[derive(Clone)]
pub(crate) struct CachedRefMetadata {
    pub(crate) ref_stamp: u64,
    pub(crate) branch_oid: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) branches: LocalBranchList,
    pub(crate) history: RecentCommitList,
    pub(crate) remotes: RemoteList,
    pub(crate) in_progress: InProgress,
    pub(crate) diff_base: String,
}

#[derive(Clone)]
struct CachedNumstat {
    key: (u64, u64, u64),
    stats: StatusCounts,
    truncated: bool,
}

#[derive(Default)]
struct IndexRefreshState {
    last_observed_stamp: Option<u64>,
    last_refreshed_stamp: Option<u64>,
    last_refresh_at: Option<Instant>,
    in_flight: bool,
}

#[derive(Clone)]
struct CachedBranchRenames {
    key: (u64, String),
    complete: bool,
    renames: HashMap<String, String>,
}

#[derive(Default)]
struct RepoStatusCache {
    ref_metadata: Option<CachedRefMetadata>,
    numstat: Option<CachedNumstat>,
    branch_renames: Option<CachedBranchRenames>,
    index_refresh: IndexRefreshState,
    last_used: u64,
}

#[derive(Default)]
struct StatusCacheStore {
    tick: u64,
    repos: HashMap<PathBuf, RepoStatusCache>,
}

impl StatusCacheStore {
    fn touch(&mut self, root: &Path) -> &mut RepoStatusCache {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if !self.repos.contains_key(root)
            && self.repos.len() >= MAX_CACHED_REPOS
            && let Some(evict) = self
                .repos
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
        {
            self.repos.remove(&evict);
        }
        let entry = self.repos.entry(root.to_path_buf()).or_default();
        entry.last_used = tick;
        entry
    }
}

fn cache() -> &'static Mutex<StatusCacheStore> {
    static CACHE: OnceLock<Mutex<StatusCacheStore>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// Drops cached Git status/numstat/rename entries under sustained memory
/// pressure while preserving `index_refresh` timestamps.
pub fn evict_under_pressure() -> usize {
    let mut guard = lock(cache());
    let mut evicted = 0;
    for entry in guard.repos.values_mut() {
        let had_data = entry.ref_metadata.is_some()
            || entry.numstat.is_some()
            || entry.branch_renames.is_some();
        entry.ref_metadata = None;
        entry.numstat = None;
        entry.branch_renames = None;
        if had_data {
            evicted += 1;
        }
    }
    evicted
}

pub(crate) fn cached_diff_base(root: &Path, current_ref_stamp: u64) -> Option<String> {
    let guard = lock(cache());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.ref_metadata.as_ref())
        .filter(|meta| meta.ref_stamp == current_ref_stamp)
        .map(|meta| meta.diff_base.clone())
}

pub(crate) fn get_branch_renames(
    root: &Path,
    current_ref_stamp: u64,
    target: &str,
) -> Option<(bool, HashMap<String, String>)> {
    let guard = lock(cache());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.branch_renames.as_ref())
        .filter(|cached| cached.key.0 == current_ref_stamp && cached.key.1 == target)
        .map(|cached| (cached.complete, cached.renames.clone()))
}

pub(crate) fn put_branch_renames(
    root: &Path,
    current_ref_stamp: u64,
    target: String,
    complete: bool,
    renames: HashMap<String, String>,
) {
    let mut guard = lock(cache());
    guard.touch(root).branch_renames = Some(CachedBranchRenames {
        key: (current_ref_stamp, target),
        complete,
        renames,
    });
}

pub(crate) fn get_ref_metadata(
    root: &Path,
    current_ref_stamp: u64,
    branch_oid: Option<&str>,
    branch: Option<&str>,
) -> Option<CachedRefMetadata> {
    let guard = lock(cache());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.ref_metadata.as_ref())
        .filter(|meta| {
            meta.ref_stamp == current_ref_stamp
                && meta.branch_oid.as_deref() == branch_oid
                && meta.branch.as_deref() == branch
        })
        .cloned()
}

pub(crate) fn put_ref_metadata(root: &Path, metadata: CachedRefMetadata) {
    let mut guard = lock(cache());
    let entry = guard.touch(root);
    entry.ref_metadata = Some(metadata);
}

pub(crate) fn get_numstat(root: &Path, key: (u64, u64, u64)) -> Option<(StatusCounts, bool)> {
    let guard = lock(cache());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.numstat.as_ref())
        .filter(|cached| cached.key == key)
        .map(|cached| (cached.stats.clone(), cached.truncated))
}

pub(crate) fn put_numstat(
    root: &Path,
    key: (u64, u64, u64),
    stats: &StatusCounts,
    truncated: bool,
) {
    let mut guard = lock(cache());
    guard.touch(root).numstat = Some(CachedNumstat {
        key,
        stats: stats.clone(),
        truncated,
    });
}

pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorktreeStat {
    Skipped,
    Missing,
    Present { len: u64, mtime: u128 },
}

pub(crate) async fn enrich_blob_hashes_and_stat_key(
    root: &Path,
    changes: &mut [FileChange],
) -> u64 {
    let paths = changes
        .iter()
        .map(|change| {
            (change.worktree_status != "unchanged")
                .then(|| root.join(&change.resource.relative_path))
        })
        .collect::<Vec<_>>();
    let stats = if paths.iter().any(Option::is_some) {
        let had_path = paths.iter().map(Option::is_some).collect::<Vec<_>>();
        tokio::task::spawn_blocking(move || stat_worktree_paths(&paths))
            .await
            .unwrap_or_else(|_| {
                had_path
                    .into_iter()
                    .map(|present| {
                        if present {
                            WorktreeStat::Missing
                        } else {
                            WorktreeStat::Skipped
                        }
                    })
                    .collect()
            })
    } else {
        vec![WorktreeStat::Skipped; paths.len()]
    };
    apply_worktree_stats(changes, &stats)
}

fn stat_worktree_paths(paths: &[Option<PathBuf>]) -> Vec<WorktreeStat> {
    paths
        .iter()
        .map(|path| {
            let Some(path) = path else {
                return WorktreeStat::Skipped;
            };
            match std::fs::symlink_metadata(path) {
                Ok(meta) => WorktreeStat::Present {
                    len: meta.len(),
                    mtime: meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0_u128, |d| d.as_nanos()),
                },
                Err(_) => WorktreeStat::Missing,
            }
        })
        .collect()
}

fn apply_worktree_stats(changes: &mut [FileChange], stats: &[WorktreeStat]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (change, stat) in changes.iter_mut().zip(stats) {
        change.resource.relative_path.hash(&mut hasher);
        match *stat {
            WorktreeStat::Skipped => {}
            WorktreeStat::Missing => 0_u8.hash(&mut hasher),
            WorktreeStat::Present { len, mtime } => {
                len.hash(&mut hasher);
                mtime.hash(&mut hasher);
                let base = change.blob_hash.as_deref().unwrap_or("wt");
                change.blob_hash = Some(format!("{base}:{len}:{mtime}"));
            }
        }
    }
    hasher.finish()
}

pub(crate) fn maybe_refresh_index(root: &Path, status_elapsed: Duration, current_stamp: u64) {
    let should_spawn = {
        let mut guard = lock(cache());
        let state = &mut guard.touch(root).index_refresh;
        let previous = state.last_observed_stamp.replace(current_stamp);
        let already_ours = state.last_refreshed_stamp == Some(current_stamp);
        let cooled_down = state
            .last_refresh_at
            .is_none_or(|last| last.elapsed() >= INDEX_REFRESH_COOLDOWN);
        let slow = status_elapsed >= SLOW_STATUS_THRESHOLD;
        let moved_and_heavy = previous.is_some_and(|prev| prev != current_stamp)
            && status_elapsed >= STAMP_MOVE_REFRESH_THRESHOLD;
        if !state.in_flight && !already_ours && cooled_down && (slow || moved_and_heavy) {
            state.in_flight = true;
            state.last_refresh_at = Some(Instant::now());
            true
        } else {
            false
        }
    };
    if !should_spawn {
        return;
    }
    let root_owned = root.to_path_buf();
    tokio::spawn(async move {
        tokio::time::sleep(INDEX_REFRESH_QUIET).await;
        let pre_stamp = tokio::task::spawn_blocking({
            let root = root_owned.clone();
            move || change_stamp(&root)
        })
        .await
        .unwrap_or(0);
        if pre_stamp != current_stamp {
            let mut guard = lock(cache());
            let state = &mut guard.touch(&root_owned).index_refresh;
            state.in_flight = false;
            state.last_refresh_at = None;
            return;
        }
        refresh_index(&root_owned).await;
        let refreshed_stamp = tokio::task::spawn_blocking({
            let root = root_owned.clone();
            move || change_stamp(&root)
        })
        .await
        .unwrap_or(current_stamp);
        let mut guard = lock(cache());
        let state = &mut guard.touch(&root_owned).index_refresh;
        state.in_flight = false;
        state.last_refreshed_stamp = Some(refreshed_stamp);
        state.last_observed_stamp = Some(refreshed_stamp);
    });
}

pub(crate) async fn refresh_index(root: &Path) {
    let folder = root.to_path_buf();
    let has_checksum = tokio::task::spawn_blocking(move || index_has_checksum(&folder)).await;
    let refresh: &[&str] = if has_checksum.unwrap_or(false) {
        &INDEX_REFRESH
    } else {
        &LOCKED_INDEX_REFRESH
    };
    let _ = crate::run_git(root, refresh, 4096).await;
}

fn index_has_checksum(root: &Path) -> bool {
    let checksum = || {
        let mut index = File::open(git_dirs(root)?.0.join("index")).ok()?;
        index.seek(SeekFrom::End(-(CHECKSUM_BYTES as i64))).ok()?;
        let mut checksum = [0; CHECKSUM_BYTES];
        index.read_exact(&mut checksum).ok()?;
        Some(checksum)
    };
    checksum().is_some_and(|checksum| checksum != [0; CHECKSUM_BYTES])
}

pub(crate) async fn current_ref_stamp(root: &Path) -> u64 {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || crate::change_stamp::ref_stamp(&root))
        .await
        .unwrap_or(0)
}
