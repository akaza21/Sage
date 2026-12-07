use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, UNIX_EPOCH},
};

use sage_domain::repository::FileChange;

use crate::{
    branches::LocalBranchList,
    change_stamp::{change_stamp, ref_stamp},
    history::RecentCommitList,
    in_progress::InProgress,
    remotes::RemoteList,
    status::NumstatByPath,
};

const MAX_CACHED_REPOS: usize = 32;
const SLOW_STATUS_THRESHOLD: Duration = Duration::from_millis(150);
const STAMP_MOVE_REFRESH_THRESHOLD: Duration = Duration::from_millis(50);
const INDEX_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);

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
    stats: NumstatByPath,
    truncated: bool,
}

#[derive(Clone, Debug)]
pub struct CachedStatusBaseline {
    pub change_stamp: u64,
    pub head_oid: Option<String>,
    pub truncated: bool,
    pub entries: Vec<(String, String)>,
}

#[derive(Default)]
struct IndexRefreshState {
    last_observed_stamp: Option<u64>,
    last_refreshed_stamp: Option<u64>,
    last_refresh_at: Option<Instant>,
    in_flight: bool,
}

#[derive(Default)]
struct RepoStatusCache {
    exact_boundary_stamp: Option<u64>,
    ref_metadata: Option<CachedRefMetadata>,
    numstat: Option<CachedNumstat>,
    baseline: Option<CachedStatusBaseline>,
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

pub(crate) fn is_cached_exact_boundary(root: &Path, current_ref_stamp: u64) -> bool {
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.exact_boundary_stamp)
        == Some(current_ref_stamp)
}

pub(crate) fn record_exact_boundary(root: &Path, current_ref_stamp: u64) {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.touch(root).exact_boundary_stamp = Some(current_ref_stamp);
}

pub(crate) fn cached_diff_base(root: &Path, current_ref_stamp: u64) -> Option<String> {
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.ref_metadata.as_ref())
        .filter(|meta| meta.ref_stamp == current_ref_stamp)
        .map(|meta| meta.diff_base.clone())
}

pub(crate) fn get_ref_metadata(
    root: &Path,
    current_ref_stamp: u64,
    branch_oid: Option<&str>,
    branch: Option<&str>,
) -> Option<CachedRefMetadata> {
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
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
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.touch(root);
    entry.exact_boundary_stamp = Some(metadata.ref_stamp);
    entry.ref_metadata = Some(metadata);
}

pub(crate) fn get_numstat(root: &Path, key: (u64, u64, u64)) -> Option<(NumstatByPath, bool)> {
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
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
    stats: &NumstatByPath,
    truncated: bool,
) {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.touch(root).numstat = Some(CachedNumstat {
        key,
        stats: stats.clone(),
        truncated,
    });
}

pub(crate) fn record_status_baseline(
    root: &Path,
    stamp: u64,
    head_oid: Option<String>,
    truncated: bool,
    changes: &[FileChange],
) {
    let entries = changes
        .iter()
        .map(|change| {
            let xy = porcelain_v1_xy(&change.index_status, &change.worktree_status);
            (change.resource.relative_path.clone(), xy)
        })
        .collect();
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.touch(root).baseline = Some(CachedStatusBaseline {
        change_stamp: stamp,
        head_oid,
        truncated,
        entries,
    });
}

pub fn cached_status_baseline(root: &Path) -> Option<CachedStatusBaseline> {
    let current = change_stamp(root);
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .repos
        .get(root)
        .and_then(|entry| entry.baseline.as_ref())
        .filter(|baseline| baseline.change_stamp == current)
        .cloned()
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
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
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
        let _ = crate::run_git(&root_owned, &["update-index", "-q", "--refresh"], 4096).await;
        let refreshed_stamp = change_stamp(&root_owned);
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut guard.touch(&root_owned).index_refresh;
        state.in_flight = false;
        state.last_refreshed_stamp = Some(refreshed_stamp);
        state.last_observed_stamp = Some(refreshed_stamp);
    });
}

pub(crate) fn current_ref_stamp(root: &Path) -> u64 {
    ref_stamp(root)
}

fn porcelain_v1_xy(index_status: &str, worktree_status: &str) -> String {
    if worktree_status == "untracked" {
        return "??".into();
    }
    let code = |status: &str| match status {
        "modified" => 'M',
        "typeChanged" => 'T',
        "added" => 'A',
        "deleted" => 'D',
        "renamed" => 'R',
        "copied" => 'C',
        "conflicted" => 'U',
        _ => ' ',
    };
    let mut xy = String::with_capacity(2);
    xy.push(code(index_status));
    xy.push(code(worktree_status));
    xy
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sage_domain::{repository::FileChange, resource::ResourceRef};

    use super::*;

    fn change(path: &str, worktree_status: &str) -> FileChange {
        FileChange {
            resource: ResourceRef {
                root_id: "root".into(),
                relative_path: path.into(),
            },
            original_resource: None,
            index_status: "unchanged".into(),
            worktree_status: worktree_status.into(),
            additions: None,
            deletions: None,
            blob_hash: Some("blob".into()),
        }
    }

    #[test]
    fn only_changed_worktree_entries_are_stat_and_fingerprinted() {
        let root = std::env::temp_dir().join(format!("sage-status-stat-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("staged.txt"), "staged").unwrap();
        fs::write(root.join("edited.txt"), "edited!").unwrap();
        let paths = [
            change("staged.txt", "unchanged"),
            change("edited.txt", "modified"),
            change("gone.txt", "deleted"),
        ]
        .map(|change| {
            (change.worktree_status != "unchanged")
                .then(|| root.join(&change.resource.relative_path))
        });

        let stats = stat_worktree_paths(&paths);

        assert_eq!(stats[0], WorktreeStat::Skipped);
        assert!(matches!(stats[1], WorktreeStat::Present { len: 7, .. }));
        assert_eq!(stats[2], WorktreeStat::Missing);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn offloaded_stat_key_matches_inline_stat_and_tracks_edits() {
        let root = std::env::temp_dir().join(format!("sage-status-stat-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("edited.txt"), "one").unwrap();
        let fresh = || {
            vec![
                change("staged.txt", "unchanged"),
                change("edited.txt", "modified"),
            ]
        };

        let mut offloaded = fresh();
        let key = enrich_blob_hashes_and_stat_key(&root, &mut offloaded).await;
        let mut inline = fresh();
        let paths = vec![None, Some(root.join("edited.txt"))];
        let inline_key = apply_worktree_stats(&mut inline, &stat_worktree_paths(&paths));

        assert_eq!(key, inline_key);
        let hashes = |changes: &[FileChange]| {
            changes
                .iter()
                .map(|change| change.blob_hash.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(hashes(&offloaded), hashes(&inline));
        assert_eq!(offloaded[0].blob_hash.as_deref(), Some("blob"));
        assert!(
            offloaded[1]
                .blob_hash
                .as_deref()
                .unwrap()
                .starts_with("blob:3:")
        );
        fs::write(root.join("edited.txt"), "longer").unwrap();
        let mut edited = fresh();
        assert_ne!(
            enrich_blob_hashes_and_stat_key(&root, &mut edited).await,
            key
        );
        let mut unchanged = vec![change("staged.txt", "unchanged")];
        enrich_blob_hashes_and_stat_key(&root, &mut unchanged).await;
        assert_eq!(hashes(&unchanged), [Some("blob".to_owned())]);
        fs::remove_dir_all(root).unwrap();
    }
}
