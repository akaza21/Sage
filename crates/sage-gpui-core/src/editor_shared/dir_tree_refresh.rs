//! Leaf directory-tree types, refresh task, and subtree helpers (`#1406`) with zero dependency
//! on `dir_tree`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;

use gpui::{Context, Entity, Task};
use sage_domain::project::{DirectoryListing, ProjectSummary, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_repo_state::WatchDirtyDirs;
use sage_workspace::directory_skip::skip_workspace_directory_name;

use crate::runtime::{BackendRuntime, MAX_EXPLORER_ENTRIES};
use crate::state::WorkbenchState;

pub type DirKey = (String, String);
pub(super) type DirRefreshEntry = (DirKey, Result<DirectoryListing, (String, bool)>);

const MAX_TREE_DEPTH: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootErrorPolicy {
    StickyUntilRootReload,
    ClearOnAnyListing,
}

pub struct TreeRow {
    pub entry: WorkspaceEntry,
    pub depth: usize,
    pub expanded: bool,
}

pub(super) fn parent_dir_key(key: &DirKey) -> DirKey {
    let parent = key.1.rsplit_once('/').map_or("", |(p, _)| p);
    (key.0.clone(), parent.to_owned())
}

pub(super) fn is_same_or_descendant(candidate: &DirKey, ancestor: &DirKey) -> bool {
    if candidate.0 != ancestor.0 {
        return false;
    }
    if ancestor.1.is_empty() {
        return true;
    }
    candidate.1 == ancestor.1
        || candidate
            .1
            .strip_prefix(&ancestor.1)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn res_key(resource: &ResourceRef) -> DirKey {
    (resource.root_id.clone(), resource.relative_path.clone())
}

pub(super) fn active_project_and_runtime(
    state: &Entity<WorkbenchState>,
    cx: &gpui::App,
) -> Option<(ProjectSummary, BackendRuntime)> {
    let st = state.read(cx);
    let p = st.active_project.as_ref()?;
    (!st.is_active_project_private()).then(|| (p.clone(), st.runtime.clone()))
}

pub(super) fn is_skipped(entry: &WorkspaceEntry, at_root: bool) -> bool {
    let target =
        (cfg!(windows) && entry.name.eq_ignore_ascii_case("target")) || entry.name == "target";
    skip_workspace_directory_name(OsStr::new(&entry.name)) || (at_root && target)
}

pub(super) fn collect_dirty_refresh_dirs(
    project: &ProjectSummary,
    dirty: impl IntoIterator<Item = DirKey>,
    dir_cache: &HashMap<DirKey, Vec<WorkspaceEntry>>,
    expanded_dirs: &HashSet<DirKey>,
) -> Vec<DirKey> {
    let mut dirs: Vec<DirKey> = Vec::new();
    for key in dirty {
        if !project.roots.iter().any(|r| r.id == key.0) {
            continue;
        }
        if !key.1.is_empty() && (dir_cache.contains_key(&key) || expanded_dirs.contains(&key)) {
            let parent = parent_dir_key(&key);
            if (parent.1.is_empty()
                || dir_cache.contains_key(&parent)
                || expanded_dirs.contains(&parent))
                && !dirs.contains(&parent)
            {
                dirs.push(parent);
            }
        }
        if (key.1.is_empty() || dir_cache.contains_key(&key) || expanded_dirs.contains(&key))
            && !dirs.contains(&key)
        {
            dirs.push(key);
        }
    }
    dirs
}

pub(super) struct DirTreeMaps<'a> {
    pub(super) dir_cache: &'a HashMap<DirKey, Vec<WorkspaceEntry>>,
    pub(super) expanded_dirs: &'a HashSet<DirKey>,
    pub(super) truncated_dirs: &'a HashSet<DirKey>,
}

pub(super) fn collect_rows_under(
    maps: &DirTreeMaps<'_>,
    root_id: &str,
    rel_path: &str,
    depth: usize,
    out: &mut Vec<TreeRow>,
    capped: &mut bool,
) {
    if out.len() >= MAX_EXPLORER_ENTRIES || depth > MAX_TREE_DEPTH {
        *capped |= out.len() >= MAX_EXPLORER_ENTRIES;
        return;
    }
    let dir_key = (root_id.to_owned(), rel_path.to_owned());
    *capped |= maps.truncated_dirs.contains(&dir_key);
    let Some(entries) = maps.dir_cache.get(&dir_key) else {
        return;
    };
    for entry in entries.iter().filter(|e| !is_skipped(e, depth == 0)) {
        if out.len() >= MAX_EXPLORER_ENTRIES {
            *capped = true;
            break;
        }
        let key = res_key(&entry.resource);
        let expanded = entry.kind == "directory" && maps.expanded_dirs.contains(&key);
        out.push(TreeRow {
            entry: entry.clone(),
            depth,
            expanded,
        });
        if expanded {
            collect_rows_under(maps, &key.0, &key.1, depth + 1, out, capped);
        }
    }
}

pub(super) fn spawn_dir_refresh<V: 'static>(
    pid: String,
    runtime: BackendRuntime,
    dirs: Vec<DirKey>,
    force_refresh: bool,
    on_done: impl FnOnce(&mut V, Vec<DirRefreshEntry>, Option<u64>, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let exec = cx.background_executor();
        let (dir_gen, results) = exec
            .spawn(async move {
                let dir_gen = runtime.explorer_dir_generation(&pid);
                let results = runtime.list_directories_with_refresh(&pid, &dirs, force_refresh);
                (dir_gen, results)
            })
            .await;
        let _ = this.update(cx, |view, cx| {
            on_done(view, results, dir_gen, cx);
            cx.notify();
        });
    })
}

/// Breadth-first selection of `seeds` plus their visible expanded descendants, capped at
/// `max_expanded` descendants; hidden folders under collapsed parents never consume the cap.
pub fn select_visible_refresh_subtree(
    seeds: &[DirKey],
    expanded_dirs: &HashSet<DirKey>,
    dir_cache: &HashMap<DirKey, Vec<WorkspaceEntry>>,
    max_expanded: usize,
) -> Vec<DirKey> {
    let mut out = seeds.to_vec();
    let mut queue: VecDeque<DirKey> = seeds.iter().cloned().collect();
    let mut added = 0usize;
    while let Some(parent) = queue.pop_front().filter(|_| added < max_expanded) {
        let Some(entries) = dir_cache.get(&parent) else {
            continue;
        };
        for child in entries
            .iter()
            .filter(|e| e.kind == "directory" && !is_skipped(e, parent.1.is_empty()))
            .map(|e| res_key(&e.resource))
            .filter(|k| expanded_dirs.contains(k))
        {
            out.push(child.clone());
            queue.push_back(child);
            added += 1;
            if added >= max_expanded {
                break;
            }
        }
    }
    out
}

pub(super) fn merge_pending_dirty(slot: &mut WatchDirtyDirs, dirty: WatchDirtyDirs, max: usize) {
    match (slot, dirty) {
        (WatchDirtyDirs::FullResync, _) | (_, WatchDirtyDirs::None) => {}
        (slot, WatchDirtyDirs::FullResync) => *slot = WatchDirtyDirs::FullResync,
        (slot @ WatchDirtyDirs::None, next) => *slot = next,
        (WatchDirtyDirs::Dirs(cur), WatchDirtyDirs::Dirs(dirs))
            if cur.len().saturating_add(dirs.len()) <= max =>
        {
            cur.extend(dirs);
        }
        (slot, _) => *slot = WatchDirtyDirs::FullResync,
    }
}
