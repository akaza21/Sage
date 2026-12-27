//! A cheap fingerprint of the Git files that change when a commit, checkout,
//! stage, merge, fetch or push happens outside Sage. `sage-repo-state`
//! compares it on window focus and on background-turn activity to decide
//! whether a Git status run is needed, so it only reads metadata of a few
//! files per root and never runs Git.

use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_POINTER_BYTES: u64 = 1024;
const MAX_REMOTES: usize = 8;
const MAX_REF_DIRS: usize = 64;
/// A linked worktree has its own.
const CHECKOUT_FILES: &[&str] = &[
    "HEAD",
    "index",
    "FETCH_HEAD",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "ORIG_HEAD",
    "rebase-merge",
    "rebase-apply",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepoStamps {
    pub change: u64,
    pub refs: u64,
    pub stash: u64,
}

/// Changes whenever `HEAD`, the index, the config, a branch, a remote branch,
/// packed refs, stashes, or an in-progress merge or rebase change.
pub fn change_stamp(root: &Path) -> u64 {
    repo_stamps(root).change
}

/// Like [`change_stamp`], excluding `.git/index` and `refs/stash`, and folding
/// in `HEAD` and ref names/targets so staging/unstaging or stashing does not
/// invalidate cached branches, history, remotes, or commit graphs.
pub fn ref_stamp(root: &Path) -> u64 {
    repo_stamps(root).refs
}

/// Changes whenever `refs/stash` or `packed-refs` change.
pub fn stash_stamp(root: &Path) -> u64 {
    let mut stash_hasher = DefaultHasher::new();
    let Some((_, common)) = git_dirs(root) else {
        return stash_hasher.finish();
    };
    hash_metadata(&mut stash_hasher, &common.join("refs/stash"));
    hash_metadata(&mut stash_hasher, &common.join("packed-refs"));
    stash_hasher.finish()
}

pub fn repo_stamps(root: &Path) -> RepoStamps {
    let mut change_hasher = DefaultHasher::new();
    let mut ref_hasher = DefaultHasher::new();
    let mut stash_hasher = DefaultHasher::new();
    let dot_git = root.join(".git");
    // Only whether it is there: Git creates and renames lock files in it.
    let dot_git_is_dir = fs::symlink_metadata(&dot_git)
        .ok()
        .map(|metadata| metadata.is_dir());
    dot_git_is_dir.hash(&mut change_hasher);
    dot_git_is_dir.hash(&mut ref_hasher);
    let Some(git_dir) = git_dir(root, &dot_git) else {
        return RepoStamps {
            change: change_hasher.finish(),
            refs: ref_hasher.finish(),
            stash: stash_hasher.finish(),
        };
    };
    let common = common_dir(&git_dir);
    for name in CHECKOUT_FILES {
        let path = git_dir.join(name);
        if *name == "index" {
            hash_metadata(&mut change_hasher, &path);
        } else {
            hash_metadata_pair(&mut change_hasher, &mut ref_hasher, &path);
        }
    }
    for name in [
        "packed-refs",
        "FETCH_HEAD",
        "config",
        "info/exclude",
        "refs/remotes",
    ] {
        let path = common.join(name);
        hash_metadata_pair(&mut change_hasher, &mut ref_hasher, &path);
        if name == "packed-refs" {
            hash_metadata(&mut stash_hasher, &path);
        }
    }
    let stash_path = common.join("refs/stash");
    hash_metadata(&mut change_hasher, &stash_path);
    hash_metadata(&mut stash_hasher, &stash_path);

    let mut ref_dir_budget = MAX_REF_DIRS;
    hash_ref_dirs(
        &mut change_hasher,
        &mut ref_hasher,
        &common.join("refs/heads"),
        &mut ref_dir_budget,
    );
    let mut remotes = fs::read_dir(common.join("refs/remotes"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    remotes.sort();
    remotes.truncate(MAX_REMOTES);
    for remote in &remotes {
        hash_ref_dirs(
            &mut change_hasher,
            &mut ref_hasher,
            remote,
            &mut ref_dir_budget,
        );
    }
    let mut tag_dir_budget = MAX_REF_DIRS;
    hash_ref_dirs(
        &mut change_hasher,
        &mut ref_hasher,
        &common.join("refs/tags"),
        &mut tag_dir_budget,
    );
    let head = read_pointer(&git_dir.join("HEAD"));
    head.hash(&mut ref_hasher);
    // Hash small config content so same-tick `git remote add` / upstream
    // changes in tests always invalidate ref-level caches.
    hash_small_file(&mut ref_hasher, &common.join("config"), 64 * 1024);
    if let Some(branch) = head
        .as_deref()
        .and_then(|head| head.strip_prefix("ref: refs/heads/"))
        .filter(|branch| safe_ref_path(branch))
    {
        // A branch in a folder (`feature/one`) changes that folder only.
        let branch_ref = common.join("refs/heads").join(branch);
        hash_metadata_pair(&mut change_hasher, &mut ref_hasher, &branch_ref);
        read_pointer(&branch_ref).hash(&mut ref_hasher);
        for remote in &remotes {
            let remote_ref = remote.join(branch);
            hash_metadata_pair(&mut change_hasher, &mut ref_hasher, &remote_ref);
            read_pointer(&remote_ref).hash(&mut ref_hasher);
        }
    }
    hash_worktrees_dir(
        &mut change_hasher,
        &mut ref_hasher,
        &common.join("worktrees"),
    );
    RepoStamps {
        change: change_hasher.finish(),
        refs: ref_hasher.finish(),
        stash: stash_hasher.finish(),
    }
}

fn hash_worktrees_dir(
    change_hasher: &mut DefaultHasher,
    ref_hasher: &mut DefaultHasher,
    worktrees_dir: &Path,
) {
    hash_metadata_pair(change_hasher, ref_hasher, worktrees_dir);
    let Ok(entries) = fs::read_dir(worktrees_dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    children.sort();
    children.truncate(256);
    for child in children {
        child.file_name().hash(change_hasher);
        child.file_name().hash(ref_hasher);
        hash_metadata_pair(change_hasher, ref_hasher, &child.join("gitdir"));
        let head_path = child.join("HEAD");
        hash_metadata_pair(change_hasher, ref_hasher, &head_path);
        let head = read_pointer(&head_path);
        head.hash(change_hasher);
        head.hash(ref_hasher);
        hash_metadata_pair(change_hasher, ref_hasher, &child.join("locked"));
    }
}

fn hash_metadata_pair(a: &mut DefaultHasher, b: &mut DefaultHasher, path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        0_u8.hash(a);
        0_u8.hash(b);
        return;
    };
    let is_dir = metadata.is_dir();
    let len = metadata.len();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|time| time.as_nanos());
    for hasher in [a, b] {
        1_u8.hash(hasher);
        is_dir.hash(hasher);
        len.hash(hasher);
        mtime.hash(hasher);
    }
}

fn hash_small_file(hasher: &mut DefaultHasher, path: &Path, max_bytes: u64) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if !metadata.is_file() || metadata.len() > max_bytes {
        return;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    if fs::File::open(path)
        .ok()
        .and_then(|file| file.take(max_bytes).read_to_end(&mut bytes).ok())
        .is_some()
    {
        bytes.hash(hasher);
    }
}

fn hash_ref_dirs(
    change_hasher: &mut DefaultHasher,
    ref_hasher: &mut DefaultHasher,
    dir: &Path,
    budget: &mut usize,
) {
    let mut queue = std::collections::VecDeque::from([dir.to_path_buf()]);
    while let Some(current) = queue.pop_front() {
        hash_metadata_pair(change_hasher, ref_hasher, &current);
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        let mut children: Vec<PathBuf> = Vec::new();
        let mut names: Vec<std::ffi::OsString> = Vec::new();
        for entry in entries.flatten() {
            if names.len() < 512 {
                names.push(entry.file_name());
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                children.push(entry.path());
            }
        }
        names.sort();
        names.hash(ref_hasher);
        children.sort();
        for child in children {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            queue.push_back(child);
        }
    }
}

fn hash_metadata(hasher: &mut DefaultHasher, path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        0_u8.hash(hasher);
        return;
    };
    1_u8.hash(hasher);
    metadata.is_dir().hash(hasher);
    metadata.len().hash(hasher);
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .hash(hasher);
}

/// The checkout's Git directory and its common directory (they differ in a
/// linked worktree), resolved from `.git` without running Git. `None` when
/// `root` has no usable `.git` entry or it points at a network share.
pub fn git_dirs(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let git_dir = git_dir(root, &root.join(".git"))?;
    let common = common_dir(&git_dir);
    Some((git_dir, common))
}

/// The first line of a small Git pointer file such as `HEAD`, bounded to
/// 1 KiB and never opening a pipe.
pub fn read_pointer_line(path: &Path) -> Option<String> {
    read_pointer(path)
}

fn git_dir(root: &Path, dot_git: &Path) -> Option<PathBuf> {
    let metadata = fs::symlink_metadata(dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git.to_path_buf());
    }
    if !metadata.is_file() {
        return None;
    }
    let pointer = read_pointer(dot_git)?;
    let target = pointer.strip_prefix("gitdir:")?.trim();
    // A network share would be reached every second.
    if target.starts_with("\\\\") || target.starts_with("//") {
        return None;
    }
    Some(root.join(target))
}

fn common_dir(git_dir: &Path) -> PathBuf {
    read_pointer(&git_dir.join("commondir"))
        .map(|common| git_dir.join(common))
        .unwrap_or_else(|| git_dir.to_path_buf())
}

fn read_pointer(path: &Path) -> Option<String> {
    // Opening a pipe would block.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_POINTER_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

fn safe_ref_path(branch: &str) -> bool {
    !branch.is_empty()
        && branch
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && !branch.contains('\\')
}
