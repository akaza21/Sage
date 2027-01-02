//! Shared bounded directory-tree cache for the Editor Explorer rail and the Agent Files tree.
//!
//! Generation-scoped caching (`#1406`) reuses already-listed directories within an unchanged
//! watcher generation on folder expand, handles dirty subtrees + parents with recursive pruning
//! without escalating to full resync, and bypasses cache cleanly on explicit user refresh.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Entity, Task};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_repo_state::WatchDirtyDirs;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

pub use super::dir_tree_refresh::{
    DirKey, RootErrorPolicy, TreeRow, select_visible_refresh_subtree,
};
use super::dir_tree_refresh::{
    DirRefreshEntry, active_project_and_runtime, collect_dirty_refresh_dirs, collect_rows_under,
    is_same_or_descendant, merge_pending_dirty, res_key, spawn_dir_refresh,
};

pub type DirTreeAccessor<V> = fn(&mut V) -> &mut DirTreeCache;

const MAX_REFRESH_EXPANDED_DIRS: usize = 16;
const MAX_PENDING_DIRTY_DIRS: usize = 64;

pub struct DirTreeCache {
    policy: RootErrorPolicy,
    project_id: Option<String>,
    expanded_dirs: HashSet<DirKey>,
    dir_cache: HashMap<DirKey, Vec<WorkspaceEntry>>,
    cached_gen: HashMap<DirKey, u64>,
    truncated_dirs: HashSet<DirKey>,
    error: Option<String>,
    loading: bool,
    revision: u64,
    load_task: Option<Task<()>>,
    pending_dirty: WatchDirtyDirs,
    expand_tasks: HashMap<DirKey, Task<()>>,
}

impl DirTreeCache {
    pub fn new(policy: RootErrorPolicy) -> Self {
        Self {
            policy,
            project_id: None,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            cached_gen: HashMap::new(),
            truncated_dirs: HashSet::new(),
            error: None,
            loading: false,
            revision: 0,
            load_task: None,
            pending_dirty: WatchDirtyDirs::None,
            expand_tasks: HashMap::new(),
        }
    }

    pub fn project_id(&self) -> Option<&str> {
        self.project_id.as_deref()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_loading(&self) -> bool {
        self.loading
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn is_empty(&self) -> bool {
        self.dir_cache.is_empty()
    }

    pub fn is_dir(&self, resource: &ResourceRef) -> bool {
        self.dir_cache
            .values()
            .flatten()
            .any(|e| e.resource == *resource && e.kind == "directory")
    }

    /// True when `key` is already cached at the given watcher generation (`#1406`).
    pub fn is_fresh_at_generation(&self, key: &DirKey, generation: Option<u64>) -> bool {
        let Some(generation) = generation else {
            return false;
        };
        self.dir_cache.contains_key(key) && self.cached_gen.get(key).copied() == Some(generation)
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn reset(&mut self, project_id: Option<String>) {
        let revision = self.revision.wrapping_add(1);
        *self = Self::new(self.policy);
        self.project_id = project_id;
        self.revision = revision;
    }

    pub fn collapse_all(&mut self) {
        self.expanded_dirs.clear();
        self.expand_tasks.clear();
        self.bump();
    }

    pub fn keep_expanded_after_move(&mut self, from: &ResourceRef, to: &ResourceRef) {
        self.expanded_dirs = std::mem::take(&mut self.expanded_dirs)
            .into_iter()
            .map(|(root_id, relative_path)| {
                let f = ResourceRef {
                    root_id,
                    relative_path,
                };
                res_key(&f.after_move(from, to).unwrap_or(f))
            })
            .collect();
        self.bump();
    }

    pub fn expand_path(&mut self, root_id: &str, rel_path: &str) -> Vec<DirKey> {
        let mut required = vec![(root_id.to_owned(), String::new())];
        let mut acc = String::new();
        for seg in rel_path.trim().trim_matches('/').split('/') {
            if seg.is_empty() {
                continue;
            }
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            let key = (root_id.to_owned(), acc.clone());
            self.expanded_dirs.insert(key.clone());
            required.push(key);
        }
        self.bump();
        required
    }

    pub fn load_roots<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        extra_dirs: &[DirKey],
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        self.load_roots_with_force(state, extra_dirs, false, accessor, cx);
    }

    pub fn load_roots_with_force<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        extra_dirs: &[DirKey],
        force_refresh: bool,
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        self.error = None;
        if force_refresh {
            self.cached_gen.clear();
        }
        let Some((project, runtime)) = active_project_and_runtime(state, cx) else {
            (self.loading, self.load_task) = (false, None);
            return self.bump();
        };
        let roots: Vec<DirKey> = project
            .roots
            .iter()
            .map(|r| (r.id.clone(), String::new()))
            .collect();
        let has_root = |k: &DirKey| roots.iter().any(|r| r.0 == k.0);
        let mut dirs: Vec<DirKey> = extra_dirs.iter().filter(|k| has_root(k)).cloned().collect();
        let max = MAX_REFRESH_EXPANDED_DIRS;
        let budget = dirs.len().max(max + roots.len());
        let visible =
            select_visible_refresh_subtree(&roots, &self.expanded_dirs, &self.dir_cache, max);
        let unread = self
            .expanded_dirs
            .iter()
            .filter(|k| !self.dir_cache.contains_key(*k) && has_root(k));
        for key in visible.into_iter().chain(unread.cloned()) {
            if (dirs.len() < budget || roots.contains(&key)) && !dirs.contains(&key) {
                dirs.push(key);
            }
        }
        (self.pending_dirty, self.loading) = (WatchDirtyDirs::None, true);
        self.bump();
        let st = Some(state.clone());
        let pid = project.id;
        self.load_task = Some(spawn_refresh(
            pid,
            runtime,
            dirs,
            force_refresh,
            None,
            st,
            accessor,
            cx,
        ));
    }

    pub fn refresh_dirty<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        dirty: WatchDirtyDirs,
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        if self.load_task.is_some() {
            merge_pending_dirty(&mut self.pending_dirty, dirty, MAX_PENDING_DIRTY_DIRS);
            return;
        }
        let dirty = match dirty {
            WatchDirtyDirs::None => return,
            WatchDirtyDirs::FullResync => return self.load_roots(state, &[], accessor, cx),
            WatchDirtyDirs::Dirs(dirs) => dirs,
        };
        let Some((project, runtime)) = active_project_and_runtime(state, cx) else {
            return;
        };
        let dirs =
            collect_dirty_refresh_dirs(&project, dirty, &self.dir_cache, &self.expanded_dirs);
        if dirs.is_empty() {
            return;
        }
        if dirs.len() > MAX_REFRESH_EXPANDED_DIRS + project.roots.len() {
            return self.load_roots(state, &[], accessor, cx);
        }
        let st = Some(state.clone());
        let pid = project.id;
        self.load_task = Some(spawn_refresh(
            pid, runtime, dirs, false, None, st, accessor, cx,
        ));
    }

    pub fn toggle_dir<V: 'static>(
        &mut self,
        key: DirKey,
        target: Option<(String, BackendRuntime)>,
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        if self.expanded_dirs.remove(&key) {
            self.expand_tasks.remove(&key);
            return self.bump();
        }
        self.expanded_dirs.insert(key.clone());
        self.bump();
        let Some((pid, runtime)) = target else {
            return;
        };
        let current_gen = runtime.explorer_dir_generation(&pid);
        let max = MAX_REFRESH_EXPANDED_DIRS;
        let seeds = std::slice::from_ref(&key);
        let dirs: Vec<DirKey> =
            select_visible_refresh_subtree(seeds, &self.expanded_dirs, &self.dir_cache, max)
                .into_iter()
                .filter(|dir| !self.is_fresh_at_generation(dir, current_gen))
                .collect();
        if dirs.is_empty() {
            return;
        }
        let task = spawn_refresh(
            pid,
            runtime,
            dirs,
            false,
            Some(key.clone()),
            None,
            accessor,
            cx,
        );
        self.expand_tasks.insert(key, task);
    }

    pub fn collect_rows(&self, root_id: &str, out: &mut Vec<TreeRow>, capped: &mut bool) {
        let maps = super::dir_tree_refresh::DirTreeMaps {
            dir_cache: &self.dir_cache,
            expanded_dirs: &self.expanded_dirs,
            truncated_dirs: &self.truncated_dirs,
        };
        collect_rows_under(&maps, root_id, "", 0, out, capped);
    }

    fn apply_refresh(
        &mut self,
        results: Vec<DirRefreshEntry>,
        expand_key: Option<DirKey>,
        dir_gen: Option<u64>,
    ) {
        let is_root_load = expand_key.is_none();
        if let Some(key) = expand_key {
            self.expand_tasks.remove(&key);
        } else {
            (self.loading, self.load_task) = (false, None);
        }
        let mut root_error = None;
        let mut any_ok = false;
        for (key, res) in results {
            match res {
                Ok(listing) => {
                    any_ok = true;
                    if listing.truncated {
                        self.truncated_dirs.insert(key.clone());
                    } else {
                        self.truncated_dirs.remove(&key);
                        self.prune_missing_children(&key, &listing.entries);
                    }
                    if let Some(generation) = dir_gen {
                        self.cached_gen.insert(key.clone(), generation);
                    } else {
                        self.cached_gen.remove(&key);
                    }
                    self.dir_cache.insert(key, listing.entries);
                }
                Err((err, _)) if key.1.is_empty() => root_error = Some(err),
                Err((_, true)) => self.evict_dir_recursive(&key),
                Err(_) => {}
            }
        }
        if is_root_load {
            self.error = root_error;
        } else if any_ok && self.policy == RootErrorPolicy::ClearOnAnyListing {
            self.error = None;
        }
        self.bump();
    }

    /// Evicts `key` and every cached/expanded descendant subtree under it (`#1406`).
    pub fn evict_dir_recursive(&mut self, key: &DirKey) {
        let is_target = |candidate: &DirKey| is_same_or_descendant(candidate, key);
        self.expanded_dirs.retain(|k| !is_target(k));
        self.dir_cache.retain(|k, _| !is_target(k));
        self.cached_gen.retain(|k, _| !is_target(k));
        self.truncated_dirs.retain(|k| !is_target(k));
    }

    fn prune_missing_children(&mut self, parent: &DirKey, entries: &[WorkspaceEntry]) {
        let gone: Vec<DirKey> = self
            .dir_cache
            .keys()
            .filter(|k| {
                k.0 == parent.0
                    && !k.1.is_empty()
                    && k.1.rsplit_once('/').map_or("", |(p, _)| p) == parent.1
                    && !entries
                        .iter()
                        .any(|e| e.kind == "directory" && e.resource.relative_path == k.1)
            })
            .cloned()
            .collect();
        for key in gone {
            self.evict_dir_recursive(&key);
        }
    }
}

#[expect(clippy::too_many_arguments, reason = "refresh callback adapter")]
fn spawn_refresh<V: 'static>(
    pid: String,
    runtime: BackendRuntime,
    dirs: Vec<DirKey>,
    force_refresh: bool,
    expand_key: Option<DirKey>,
    state: Option<Entity<WorkbenchState>>,
    accessor: DirTreeAccessor<V>,
    cx: &mut Context<V>,
) -> Task<()> {
    let expected_pid = pid.clone();
    spawn_dir_refresh(
        pid,
        runtime,
        dirs,
        force_refresh,
        move |view, results, dir_gen, cx| {
            let tree = accessor(view);
            if tree.project_id() != Some(expected_pid.as_str()) {
                return;
            }
            let was_root_load = expand_key.is_none();
            tree.apply_refresh(results, expand_key, dir_gen);
            if was_root_load && let Some(state) = state {
                let pending = std::mem::replace(&mut tree.pending_dirty, WatchDirtyDirs::None);
                tree.refresh_dirty(&state, pending, accessor, cx);
            }
        },
        cx,
    )
}
