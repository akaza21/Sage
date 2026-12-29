//! Spawn-free reads of a checkout's `HEAD` and remote URLs, for the sidebar
//! branch label of projects that are not active and for `prs_for_branch`.
//! Works for a normal `.git` folder and a linked worktree's `.git` file; a
//! folder nested inside a parent repository has no hint, matching Source
//! Control, which asks for the repository top level.

use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::Hash,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

use sage_git::change_stamp::{git_dirs, read_pointer_line, repo_stamps};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const SHORT_OID: usize = 7;

/// What `HEAD` names, read from disk without Git.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchHint {
    /// The branch, or `None` when `HEAD` is detached.
    pub branch: Option<String>,
    /// The first characters of the detached commit id.
    pub detached_at: Option<String>,
}

impl BranchHint {
    /// The branch name, or the short commit id of a detached `HEAD`.
    pub fn label(&self) -> Option<&str> {
        self.branch.as_deref().or(self.detached_at.as_deref())
    }
}

/// `HEAD` of the checkout at `root`, or `None` when `root` is not a checkout top level.
pub fn branch_hint(root: &Path) -> Option<BranchHint> {
    let (git_dir, _) = git_dirs(root)?;
    let head = read_pointer_line(&git_dir.join("HEAD"))?;
    if let Some(reference) = head.strip_prefix("ref:") {
        let branch = reference.trim().strip_prefix("refs/heads/")?;
        return valid_branch(branch).then(|| BranchHint {
            branch: Some(branch.to_owned()),
            detached_at: None,
        });
    }
    let oid = head.trim();
    (oid.len() >= SHORT_OID && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| BranchHint {
        branch: None,
        detached_at: Some(oid[..SHORT_OID].to_owned()),
    })
}

/// The `url` of `[remote "<name>"]` in the checkout's config, read without Git.
pub fn remote_url(root: &Path, remote: &str) -> Option<String> {
    let (_, common) = git_dirs(root)?;
    let path = common.join("config");
    if !std::fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(&path)
        .ok()?
        .take(MAX_CONFIG_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let wanted = format!("[remote \"{remote}\"]");
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line == wanted;
            continue;
        }
        if in_section
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            return Some(value.trim().to_owned()).filter(|v| !v.is_empty());
        }
    }
    None
}

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 255
        && !branch.contains(['\\', '\0'])
        && branch
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub(crate) fn dir_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

pub(crate) fn fold_repo_stamps(
    rid: &str,
    s: sage_git::change_stamp::RepoStamps,
    ref_h: &mut DefaultHasher,
    stash_h: &mut DefaultHasher,
) {
    (rid, s.refs).hash(ref_h);
    (rid, s.stash).hash(stash_h);
}

pub(crate) type ChildStamps = Vec<(PathBuf, u64)>;
pub(crate) type ParentMtimes = Vec<(PathBuf, Option<SystemTime>)>;

pub(crate) fn collect_child_stamps(
    child_ids: &[String],
    non_repos: &[String],
    root_paths: &HashMap<String, PathBuf>,
    ref_h: &mut DefaultHasher,
    stash_h: &mut DefaultHasher,
) -> (ChildStamps, ParentMtimes) {
    let mut child_stamps = Vec::with_capacity(child_ids.len());
    for rid in child_ids {
        if let Some((pid, child)) = sage_git::parse_child_root_id(rid)
            && let Some(parent) = root_paths.get(pid)
        {
            let path = parent.join(child);
            let s = repo_stamps(&path);
            child_stamps.push((path, s.change));
            fold_repo_stamps(rid, s, ref_h, stash_h);
        }
    }
    let parent_mtimes = non_repos
        .iter()
        .filter_map(|rid| root_paths.get(rid))
        .map(|p| (p.clone(), dir_mtime(p)))
        .collect();
    (child_stamps, parent_mtimes)
}
