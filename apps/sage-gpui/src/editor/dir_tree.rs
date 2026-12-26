//! Shared bounded directory-tree cache for the Editor Explorer rail and the Agent Files tree.
//!
//! Owns expanded folders, per-directory listings, truncation markers, and the async refresh
//! tasks. Refreshes are breadth-first over visible expanded folders only (capped at
//! [`MAX_REFRESH_EXPANDED_DIRS`]), results for a stale project are dropped, and folders that
//! disappear on disk are pruned. Rows are capped at [`MAX_EXPLORER_ENTRIES`] and skip `.git`,
//! `node_modules`, and a root-level `target`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;

use gpui::{Context, Entity, Task};
use sage_domain::project::{DirectoryListing, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_repo_state::WatchDirtyDirs;
use sage_workspace::directory_skip::skip_workspace_directory_name;

use crate::runtime::{BackendRuntime, MAX_EXPLORER_ENTRIES};
use crate::state::WorkbenchState;

/// `(root_id, relative_path)` of a workspace directory.
pub type DirKey = (String, String);

/// Projects a host view onto its embedded [`DirTreeCache`] so async refreshes can write back.
pub type DirTreeAccessor<V> = fn(&mut V) -> &mut DirTreeCache;

const MAX_REFRESH_EXPANDED_DIRS: usize = 16;
const MAX_PENDING_DIRTY_DIRS: usize = 64;
const MAX_TREE_DEPTH: usize = 12;

type DirRefreshEntry = (DirKey, Result<DirectoryListing, (String, bool)>);

/// How a successful folder expansion treats a previously reported root-listing error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootErrorPolicy {
    /// Only a root reload replaces the error (Agent Files tree).
    StickyUntilRootReload,
    /// Any successful directory listing clears the error (Editor Explorer).
    ClearOnAnyListing,
}

pub struct TreeRow {
    pub entry: WorkspaceEntry,
    pub depth: usize,
    pub expanded: bool,
}

pub struct DirTreeCache {
    policy: RootErrorPolicy,
    project_id: Option<String>,
    expanded_dirs: HashSet<DirKey>,
    dir_cache: HashMap<DirKey, Vec<WorkspaceEntry>>,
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
    /// True when no directory listing has been cached yet.
    pub fn is_empty(&self) -> bool {
        self.dir_cache.is_empty()
    }

    /// True when `resource` is a cached directory entry.
    pub fn is_dir(&self, resource: &ResourceRef) -> bool {
        self.dir_cache
            .values()
            .flatten()
            .any(|e| e.resource == *resource && e.kind == "directory")
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Drops every listing, expansion, and in-flight task and binds the tree to `project_id`.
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

    /// Marks every ancestor folder of `rel_path` (inclusive) expanded and returns the keys to
    /// load, root first.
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

    /// Clears the root error and reloads every root plus visible expanded folders, those that
    /// an earlier load has not listed yet, and `extra_dirs` of the active non-private project.
    pub fn load_roots<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        extra_dirs: &[DirKey],
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        self.error = None;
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
        self.load_task = Some(spawn_refresh(pid, runtime, dirs, None, st, accessor, cx));
    }

    /// Refreshes only the `dirty` directories that are cached, expanded, or roots.
    /// Queues dirty directories while a root or dirty refresh is already in flight.
    pub fn refresh_dirty<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        dirty: WatchDirtyDirs,
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        if self.load_task.is_some() {
            match (&mut self.pending_dirty, dirty) {
                (WatchDirtyDirs::FullResync, _) | (_, WatchDirtyDirs::None) => {}
                (slot, WatchDirtyDirs::FullResync) => *slot = WatchDirtyDirs::FullResync,
                (slot @ WatchDirtyDirs::None, next) => *slot = next,
                (WatchDirtyDirs::Dirs(cur), WatchDirtyDirs::Dirs(dirs))
                    if cur.len().saturating_add(dirs.len()) <= MAX_PENDING_DIRTY_DIRS =>
                {
                    cur.extend(dirs);
                }
                (slot, _) => *slot = WatchDirtyDirs::FullResync,
            }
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
        let dirs: Vec<DirKey> = dirty
            .into_iter()
            .filter(|k| {
                project.roots.iter().any(|r| r.id == k.0)
                    && (k.1.is_empty()
                        || self.dir_cache.contains_key(k)
                        || self.expanded_dirs.contains(k))
            })
            .collect();
        if dirs.is_empty() {
            return;
        }
        if dirs.len() > MAX_REFRESH_EXPANDED_DIRS + project.roots.len() {
            return self.load_roots(state, &[], accessor, cx);
        }
        let st = Some(state.clone());
        let pid = project.id;
        self.load_task = Some(spawn_refresh(pid, runtime, dirs, None, st, accessor, cx));
    }

    /// Collapses an expanded folder, or expands it and lists it (with its visible expanded
    /// subtree) for `target` = `(project_id, runtime)`.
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
        let max = MAX_REFRESH_EXPANDED_DIRS;
        let seeds = std::slice::from_ref(&key);
        let dirs = select_visible_refresh_subtree(seeds, &self.expanded_dirs, &self.dir_cache, max);
        let task = spawn_refresh(pid, runtime, dirs, Some(key.clone()), None, accessor, cx);
        self.expand_tasks.insert(key, task);
    }

    /// Flattens the visible tree under `root_id`, setting `capped` when a cap or truncated
    /// listing hides entries.
    pub fn collect_rows(&self, root_id: &str, out: &mut Vec<TreeRow>, capped: &mut bool) {
        self.collect_under(root_id, "", 0, out, capped);
    }

    fn collect_under(
        &self,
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
        *capped |= self.truncated_dirs.contains(&dir_key);
        let Some(entries) = self.dir_cache.get(&dir_key) else {
            return;
        };
        for entry in entries.iter().filter(|e| !is_skipped(e, depth == 0)) {
            if out.len() >= MAX_EXPLORER_ENTRIES {
                *capped = true;
                break;
            }
            let key = res_key(&entry.resource);
            let expanded = entry.kind == "directory" && self.expanded_dirs.contains(&key);
            out.push(TreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded {
                self.collect_under(&key.0, &key.1, depth + 1, out, capped);
            }
        }
    }

    fn apply_refresh(&mut self, results: Vec<DirRefreshEntry>, expand_key: Option<DirKey>) {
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
                    self.dir_cache.insert(key, listing.entries);
                }
                Err((err, _)) if key.1.is_empty() => root_error = Some(err),
                Err((_, true)) => self.evict_dir(&key),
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

    fn evict_dir(&mut self, key: &DirKey) {
        self.expanded_dirs.remove(key);
        self.dir_cache.remove(key);
        self.truncated_dirs.remove(key);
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
            self.evict_dir(&key);
        }
    }
}

fn res_key(resource: &ResourceRef) -> DirKey {
    (resource.root_id.clone(), resource.relative_path.clone())
}

fn active_project_and_runtime(
    state: &Entity<WorkbenchState>,
    cx: &gpui::App,
) -> Option<(sage_domain::project::ProjectSummary, BackendRuntime)> {
    let st = state.read(cx);
    let p = st.active_project.as_ref()?;
    (!st.is_active_project_private()).then(|| (p.clone(), st.runtime.clone()))
}

fn is_skipped(entry: &WorkspaceEntry, at_root: bool) -> bool {
    let target =
        (cfg!(windows) && entry.name.eq_ignore_ascii_case("target")) || entry.name == "target";
    skip_workspace_directory_name(OsStr::new(&entry.name)) || (at_root && target)
}

fn spawn_refresh<V: 'static>(
    pid: String,
    runtime: BackendRuntime,
    dirs: Vec<DirKey>,
    expand_key: Option<DirKey>,
    state: Option<Entity<WorkbenchState>>,
    accessor: DirTreeAccessor<V>,
    cx: &mut Context<V>,
) -> Task<()> {
    let expected_pid = pid.clone();
    cx.spawn(async move |this, cx| {
        let exec = cx.background_executor();
        let results = exec
            .spawn(async move { runtime.list_directories(&pid, &dirs) })
            .await;
        let _ = this.update(cx, |view, cx| {
            let tree = accessor(view);
            if tree.project_id.as_deref() != Some(expected_pid.as_str()) {
                return;
            }
            let was_root_load = expand_key.is_none();
            tree.apply_refresh(results, expand_key);
            if was_root_load && let Some(state) = state {
                let pending = std::mem::replace(&mut tree.pending_dirty, WatchDirtyDirs::None);
                tree.refresh_dirty(&state, pending, accessor, cx);
            }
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
