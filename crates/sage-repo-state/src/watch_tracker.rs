//! Per-project watcher generation tracking and Explorer dirty-directory filtering.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sage_core::sync::lock;
use sage_workspace_notify::WorkspaceNotifyBatch;

const MAX_DIRTY_EXPLORER_DIRS: usize = 64;
const MAX_DIRTY_PROJECTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchDirtyDirs {
    None,
    FullResync,
    Dirs(BTreeSet<(String, String)>),
}

#[derive(Default)]
pub(crate) struct WatchTracker {
    dirty_explorer: Mutex<HashMap<String, WatchDirtyDirs>>,
    gen_seq: AtomicU64,
    git_gens: Mutex<HashMap<String, u64>>,
    explorer_gens: Mutex<HashMap<String, u64>>,
}

impl WatchTracker {
    fn next_gen(&self) -> u64 {
        self.gen_seq.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn bump_git_gen(&self, project_id: &str) -> u64 {
        bump_map(&self.git_gens, project_id, self.next_gen())
    }

    pub(crate) fn bump_explorer_gen(&self, project_id: &str) -> u64 {
        bump_map(&self.explorer_gens, project_id, self.next_gen())
    }

    pub(crate) fn git_gen(&self, project_id: &str) -> Option<u64> {
        lock(&self.git_gens).get(project_id).copied()
    }

    pub(crate) fn explorer_gen(&self, project_id: &str) -> Option<u64> {
        lock(&self.explorer_gens).get(project_id).copied()
    }

    pub(crate) fn clear_project(&self, project_id: &str) {
        lock(&self.dirty_explorer).remove(project_id);
        lock(&self.git_gens).remove(project_id);
        lock(&self.explorer_gens).remove(project_id);
    }

    pub(crate) fn clear_all(&self) {
        lock(&self.dirty_explorer).clear();
        lock(&self.git_gens).clear();
        lock(&self.explorer_gens).clear();
    }

    pub(crate) fn record_batch(&self, project_id: &str, batch: &WorkspaceNotifyBatch) -> bool {
        let mut dirty = lock(&self.dirty_explorer);
        if !dirty.contains_key(project_id) && dirty.len() >= MAX_DIRTY_PROJECTS {
            dirty.clear();
        }
        let entry = dirty
            .entry(project_id.to_owned())
            .or_insert(WatchDirtyDirs::None);
        let mut changed = false;
        for notice in &batch.notices {
            if matches!(entry, WatchDirtyDirs::FullResync) {
                break;
            }
            if is_ignore_or_repo_rule(&notice.relative_path) {
                *entry = WatchDirtyDirs::FullResync;
                changed = true;
                break;
            }
            match notice.kind.as_str() {
                "resync" => {
                    *entry = WatchDirtyDirs::FullResync;
                    changed = true;
                }
                "created" | "deleted" => {
                    if is_sage_atomic_temp(&notice.relative_path) {
                        continue;
                    }
                    push_dirty_dir(
                        entry,
                        notice.root_id.clone(),
                        parent_dir(&notice.relative_path),
                    );
                    push_dirty_dir(entry, notice.root_id.clone(), notice.relative_path.clone());
                    changed = true;
                }
                "ignored" => {
                    push_dirty_dir(entry, notice.root_id.clone(), notice.relative_path.clone());
                    push_dirty_dir(
                        entry,
                        notice.root_id.clone(),
                        parent_dir(&notice.relative_path),
                    );
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    pub(crate) fn has_dirty_explorer_dirs(&self, project_id: &str) -> bool {
        !matches!(
            lock(&self.dirty_explorer).get(project_id),
            None | Some(WatchDirtyDirs::None)
        )
    }

    pub(crate) fn take_dirty_explorer_dirs(&self, project_id: &str) -> WatchDirtyDirs {
        lock(&self.dirty_explorer)
            .remove(project_id)
            .unwrap_or(WatchDirtyDirs::None)
    }
}

pub(crate) fn batch_invalidates_path_index(batch: &WorkspaceNotifyBatch) -> bool {
    batch.notices.iter().any(|n| {
        n.kind == "resync"
            || is_ignore_or_repo_rule(&n.relative_path)
            || (matches!(n.kind.as_str(), "created" | "deleted")
                && !is_sage_atomic_temp(&n.relative_path))
    })
}

pub(crate) fn batch_is_git_relevant(batch: &WorkspaceNotifyBatch) -> bool {
    batch
        .notices
        .iter()
        .any(|n| n.kind == "resync" || n.git_relevant != Some(false))
}

fn bump_map(map: &Mutex<HashMap<String, u64>>, project_id: &str, gen_id: u64) -> u64 {
    let mut gens = lock(map);
    if !gens.contains_key(project_id) && gens.len() >= MAX_DIRTY_PROJECTS {
        gens.clear();
    }
    gens.insert(project_id.to_owned(), gen_id);
    gen_id
}

fn push_dirty_dir(slot: &mut WatchDirtyDirs, root_id: String, rel_dir: String) {
    match slot {
        WatchDirtyDirs::FullResync => {}
        WatchDirtyDirs::None => {
            let mut dirs = BTreeSet::new();
            dirs.insert((root_id, rel_dir));
            *slot = WatchDirtyDirs::Dirs(dirs);
        }
        WatchDirtyDirs::Dirs(dirs) => {
            if dirs.len() >= MAX_DIRTY_EXPLORER_DIRS
                && !dirs.contains(&(root_id.clone(), rel_dir.clone()))
            {
                *slot = WatchDirtyDirs::FullResync;
            } else {
                dirs.insert((root_id, rel_dir));
            }
        }
    }
}

fn parent_dir(relative_path: &str) -> String {
    relative_path
        .rsplit_once('/')
        .map_or_else(String::new, |(parent, _)| parent.to_owned())
}

pub(crate) fn is_ignore_or_repo_rule(relative_path: &str) -> bool {
    let eq = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    if eq(relative_path, ".git/info/exclude")
        || relative_path
            .rsplit_once('/')
            .is_some_and(|(dir, name)| eq(name, "exclude") && dir.ends_with(".git/info"))
    {
        return true;
    }
    relative_path
        .rsplit('/')
        .next()
        .is_some_and(|name| eq(name, ".gitignore") || eq(name, ".ignore") || eq(name, ".git"))
}

pub(crate) fn is_sage_atomic_temp(relative_path: &str) -> bool {
    let Some(name) = relative_path.rsplit('/').next() else {
        return false;
    };
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".tmp") else {
        return false;
    };
    let Some((_, uuid)) = stem.rsplit_once(".sage-") else {
        return false;
    };
    uuid.len() == 36 && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}
