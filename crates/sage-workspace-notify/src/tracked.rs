#[cfg(any(target_os = "linux", test))]
use std::collections::HashSet;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, atomic::AtomicBool},
    time::UNIX_EPOCH,
};

use sage_core::error::AppError;
use sage_workspace::file_walk::MAX_WORKSPACE_FILES;

const MAX_TRACKED_PATH_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHED_ROOTS: usize = 8;
const MAX_SCOPED_FOLDERS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexStamp {
    Missing,
    File { len: u64, mtime_nanos: Option<u128> },
}

enum CachedRootIndex {
    Whole(Arc<BTreeSet<Vec<u8>>>),
    TooLarge,
}

struct CacheEntry {
    root_key: PathBuf,
    stamp: IndexStamp,
    data: CachedRootIndex,
    scoped: HashMap<String, Arc<BTreeSet<Vec<u8>>>>,
}

static TRACKED_CACHE: LazyLock<Mutex<Vec<CacheEntry>>> = LazyLock::new(Mutex::default);

pub(crate) fn clear_cache() {
    sage_core::sync::lock(&TRACKED_CACHE).clear();
}

pub(crate) fn evict_roots(roots: &[PathBuf]) {
    if roots.is_empty() {
        return;
    }
    let keys: Vec<PathBuf> = roots.iter().map(|root| root_key(root)).collect();
    sage_core::sync::lock(&TRACKED_CACHE)
        .retain(|entry| !keys.iter().any(|key| key == &entry.root_key));
}

fn root_key(root: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(root.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        root.to_path_buf()
    }
}

fn index_stamp(root: &Path) -> Option<IndexStamp> {
    let (git_dir, _) = sage_git::change_stamp::git_dirs(root)?;
    match std::fs::metadata(git_dir.join("index")) {
        Ok(meta) => Some(IndexStamp::File {
            len: meta.len(),
            mtime_nanos: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos()),
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(IndexStamp::Missing),
        Err(_) => None,
    }
}

fn lookup_cached(
    key: &Path,
    stamp: IndexStamp,
    folder: &str,
) -> Option<Option<Arc<BTreeSet<Vec<u8>>>>> {
    let mut cache = sage_core::sync::lock(&TRACKED_CACHE);
    let pos = cache
        .iter()
        .position(|entry| entry.root_key == key && entry.stamp == stamp)?;
    let entry = cache.remove(pos);
    let hit = match &entry.data {
        CachedRootIndex::Whole(set) => Some(Some(Arc::clone(set))),
        CachedRootIndex::TooLarge => entry.scoped.get(folder).cloned().map(Some),
    };
    cache.push(entry);
    hit
}

fn store_whole(key: PathBuf, stamp: IndexStamp, set: Arc<BTreeSet<Vec<u8>>>) {
    let mut cache = sage_core::sync::lock(&TRACKED_CACHE);
    cache.retain(|entry| entry.root_key != key);
    if cache.len() >= MAX_CACHED_ROOTS {
        cache.remove(0);
    }
    cache.push(CacheEntry {
        root_key: key,
        stamp,
        data: CachedRootIndex::Whole(set),
        scoped: HashMap::new(),
    });
}

fn store_scoped(key: PathBuf, stamp: IndexStamp, folder: String, set: Arc<BTreeSet<Vec<u8>>>) {
    let mut cache = sage_core::sync::lock(&TRACKED_CACHE);
    if let Some(pos) = cache
        .iter()
        .position(|entry| entry.root_key == key && entry.stamp == stamp)
    {
        let mut entry = cache.remove(pos);
        entry.data = CachedRootIndex::TooLarge;
        if entry.scoped.len() >= MAX_SCOPED_FOLDERS {
            entry.scoped.clear();
        }
        entry.scoped.insert(folder, set);
        cache.push(entry);
        return;
    }
    cache.retain(|entry| entry.root_key != key);
    if cache.len() >= MAX_CACHED_ROOTS {
        cache.remove(0);
    }
    let mut scoped = HashMap::new();
    scoped.insert(folder, set);
    cache.push(CacheEntry {
        root_key: key,
        stamp,
        data: CachedRootIndex::TooLarge,
        scoped,
    });
}

fn common_folder(paths: &BTreeMap<String, bool>) -> &str {
    let mut folder = paths
        .keys()
        .next()
        .and_then(|path| path.rsplit_once('/'))
        .map_or("", |(parent, _)| parent);
    for path in paths.keys() {
        while !folder.is_empty()
            && !path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    }
    folder
}

async fn run_ls_files(
    root: &Path,
    folder: &str,
    cancelled: Arc<AtomicBool>,
) -> Result<Option<Arc<BTreeSet<Vec<u8>>>>, AppError> {
    let pathspec = if cfg!(windows) {
        format!(":(icase,literal){folder}")
    } else {
        folder.to_string()
    };
    let mut args = vec!["ls-files", "--cached", "-z"];
    if !folder.is_empty() {
        args.extend(["--", pathspec.as_str()]);
        if cfg!(windows) {
            args.insert(0, "--no-literal-pathspecs");
        }
    }
    let output =
        sage_git::process::run_cancellable(root, &args, MAX_TRACKED_PATH_BYTES, None, cancelled)
            .await?;
    if !output.status.success() || output.stdout_truncated {
        return Ok(None);
    }
    Ok(parse(&output.stdout).map(Arc::new))
}

/// Uses `.git/index` `(mtime, size)`-cached `git ls-files` membership so repeated
/// build bursts pay 1 stat and 0 `git.exe` spawns while force-adds/removals invalidate.
pub(super) async fn all_untracked(
    root: &Path,
    paths: &BTreeMap<String, bool>,
    cancelled: Arc<AtomicBool>,
) -> Result<bool, AppError> {
    let Some(stamp) = index_stamp(root) else {
        return Ok(false);
    };
    let key_path = root_key(root);
    let folder = common_folder(paths);
    if let Some(cached) = lookup_cached(&key_path, stamp, folder) {
        return Ok(cached.is_some_and(|tracked| paths_untracked(&tracked, paths)));
    }
    if let Some(whole) = run_ls_files(root, "", Arc::clone(&cancelled)).await? {
        let ok = paths_untracked(&whole, paths);
        store_whole(key_path, stamp, whole);
        return Ok(ok);
    }
    let Some(scoped) = run_ls_files(root, folder, cancelled).await? else {
        return Ok(false);
    };
    let ok = paths_untracked(&scoped, paths);
    store_scoped(key_path, stamp, folder.to_string(), scoped);
    Ok(ok)
}

fn paths_untracked(tracked: &BTreeSet<Vec<u8>>, paths: &BTreeMap<String, bool>) -> bool {
    paths.iter().all(|(path, moved)| {
        let mut path_key = key(path.trim_end_matches('/').as_bytes());
        if tracked.contains(&path_key) {
            return false;
        }
        if !moved {
            return true;
        }
        path_key.push(b'/');
        !tracked
            .range(path_key.clone()..)
            .next()
            .is_some_and(|path| path.starts_with(&path_key))
    })
}

fn parse(bytes: &[u8]) -> Option<BTreeSet<Vec<u8>>> {
    if bytes.len() > MAX_TRACKED_PATH_BYTES {
        return None;
    }
    let mut paths = BTreeSet::new();
    if bytes.is_empty() {
        return Some(paths);
    }
    for (index, path) in bytes
        .strip_suffix(&[0])?
        .split(|byte| *byte == 0)
        .enumerate()
    {
        if index as u64 >= MAX_WORKSPACE_FILES || path.is_empty() {
            return None;
        }
        paths.insert(key(path));
    }
    Some(paths)
}

fn key(path: &[u8]) -> Vec<u8> {
    #[cfg(windows)]
    {
        path.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_vec()
    }
}

/// Returns every ancestor directory prefix containing at least one Git-tracked
/// file in `root`, reusing the `.git/index`-stamped cache when available.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn tracked_dir_prefixes(root: &Path) -> Option<HashSet<String>> {
    let stamp = index_stamp(root)?;
    let key_path = root_key(root);
    if let Some(cached) = lookup_cached(&key_path, stamp, "") {
        return cached.map(|tracked| collect_dir_prefixes(&tracked));
    }
    let whole = run_ls_files_sync(root)?;
    let dirs = collect_dir_prefixes(&whole);
    store_whole(key_path, stamp, whole);
    Some(dirs)
}

#[cfg(any(target_os = "linux", test))]
fn run_ls_files_sync(root: &Path) -> Option<Arc<BTreeSet<Vec<u8>>>> {
    let cancel = Arc::new(AtomicBool::new(false));
    let fut = run_ls_files(root, "", cancel);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            std::thread::scope(|s| s.spawn(|| handle.block_on(fut)).join().ok()?.ok().flatten())
        }
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?
            .block_on(fut)
            .ok()
            .flatten(),
    }
}

#[cfg(any(target_os = "linux", test))]
fn collect_dir_prefixes(tracked: &BTreeSet<Vec<u8>>) -> HashSet<String> {
    let mut dirs = HashSet::new();
    for raw in tracked {
        let Ok(path) = std::str::from_utf8(raw) else {
            continue;
        };
        let mut cur = path;
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if parent.is_empty() || !dirs.insert(parent.to_owned()) {
                break;
            }
            cur = parent;
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_or_over_budget_indexes_never_supply_partial_membership() {
        assert_eq!(parse(b"dist/a.js\0dist/b.js\0").unwrap().len(), 2);
        assert!(parse(b"dist/a.js\0dist/b.js").is_none());
        assert!(parse(&b"a\0".repeat(MAX_WORKSPACE_FILES as usize + 1)).is_none());
    }

    #[test]
    fn tracked_dir_prefixes_finds_ancestors_of_force_added_ignored_files() {
        use sage_test_support::{
            factories::{init_fixture_git_repo, run_fixture_git},
            temp_dir::TestTempDir,
        };
        let dir = TestTempDir::new("sage-tracked-dir-prefixes");
        let root = dir.canonicalize().unwrap();
        init_fixture_git_repo(&root);
        std::fs::create_dir_all(root.join("ignored/nested")).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        std::fs::write(root.join("ignored/nested/keep.rs"), "pub fn ok() {}\n").unwrap();
        run_fixture_git(&root, &["add", ".gitignore"]);
        run_fixture_git(&root, &["add", "-f", "ignored/nested/keep.rs"]);
        run_fixture_git(&root, &["commit", "-q", "-m", "init"]);

        let dirs = tracked_dir_prefixes(&root).expect("tracked dirs");
        assert!(dirs.contains("ignored"));
        assert!(dirs.contains("ignored/nested"));
        assert!(!dirs.contains("target"));
    }
}
