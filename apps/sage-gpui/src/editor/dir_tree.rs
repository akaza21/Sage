//! Shared bounded directory-tree cache for the Editor Explorer rail and the Agent Files tree.
//!
//! Owns expanded folders, per-directory listings, truncation markers, and the async refresh
//! tasks. Refreshes are breadth-first over visible expanded folders only (capped at
//! [`MAX_REFRESH_EXPANDED_DIRS`]), results for a stale project are dropped, and folders that
//! disappear on disk are pruned. Rows are capped at [`MAX_EXPLORER_ENTRIES`] and skip `.git`,
//! `node_modules`, and a root-level `target`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;

use gpui::{Context, Entity, Task};
use sage_domain::project::{DirectoryListing, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_workspace::directory_skip::skip_workspace_directory_name;

use crate::runtime::{BackendRuntime, MAX_EXPLORER_ENTRIES};
use crate::state::WorkbenchState;

/// `(root_id, relative_path)` of a workspace directory.
pub type DirKey = (String, String);

/// Projects a host view onto its embedded [`DirTreeCache`] so async refreshes can write back.
pub type DirTreeAccessor<V> = fn(&mut V) -> &mut DirTreeCache;

const MAX_REFRESH_EXPANDED_DIRS: usize = 16;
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
        self.project_id = project_id;
        self.expanded_dirs.clear();
        self.dir_cache.clear();
        self.truncated_dirs.clear();
        self.error = None;
        self.loading = false;
        self.load_task = None;
        self.expand_tasks.clear();
        self.bump();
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
                let folder = ResourceRef {
                    root_id,
                    relative_path,
                };
                let folder = folder.after_move(from, to).unwrap_or(folder);
                (folder.root_id, folder.relative_path)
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
            self.loading = false;
            self.load_task = None;
            self.bump();
            return;
        };
        let roots: Vec<DirKey> = project
            .roots
            .iter()
            .map(|r| (r.id.clone(), String::new()))
            .collect();
        let mut dirs: Vec<DirKey> = extra_dirs
            .iter()
            .filter(|k| roots.iter().any(|r| r.0 == k.0))
            .cloned()
            .collect();
        let budget = dirs.len().max(MAX_REFRESH_EXPANDED_DIRS + roots.len());
        let visible = select_visible_refresh_subtree(
            &roots,
            &self.expanded_dirs,
            &self.dir_cache,
            MAX_REFRESH_EXPANDED_DIRS,
        );
        let unread = self
            .expanded_dirs
            .iter()
            .filter(|k| !self.dir_cache.contains_key(*k) && roots.iter().any(|r| r.0 == k.0))
            .cloned();
        for key in visible.into_iter().chain(unread) {
            if (dirs.len() < budget || roots.contains(&key)) && !dirs.contains(&key) {
                dirs.push(key);
            }
        }
        self.loading = true;
        self.bump();
        self.load_task = Some(spawn_refresh(project.id, runtime, dirs, None, accessor, cx));
    }

    /// Refreshes only the `dirty` directories that are cached, expanded, or roots.
    pub fn refresh_dirty<V: 'static>(
        &mut self,
        state: &Entity<WorkbenchState>,
        dirty: &BTreeSet<DirKey>,
        accessor: DirTreeAccessor<V>,
        cx: &mut Context<V>,
    ) {
        let Some((project, runtime)) = active_project_and_runtime(state, cx) else {
            return;
        };
        let dirs: Vec<DirKey> = dirty
            .iter()
            .filter(|k| {
                project.roots.iter().any(|r| r.id == k.0)
                    && (k.1.is_empty()
                        || self.dir_cache.contains_key(*k)
                        || self.expanded_dirs.contains(*k))
            })
            .cloned()
            .collect();
        if dirs.is_empty() {
            return;
        }
        if dirs.len() > MAX_REFRESH_EXPANDED_DIRS + project.roots.len() {
            return self.load_roots(state, &[], accessor, cx);
        }
        self.load_task = Some(spawn_refresh(project.id, runtime, dirs, None, accessor, cx));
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
            self.bump();
            return;
        }
        self.expanded_dirs.insert(key.clone());
        self.bump();
        let Some((pid, runtime)) = target else {
            return;
        };
        let dirs = select_visible_refresh_subtree(
            std::slice::from_ref(&key),
            &self.expanded_dirs,
            &self.dir_cache,
            MAX_REFRESH_EXPANDED_DIRS,
        );
        let task = spawn_refresh(pid, runtime, dirs, Some(key.clone()), accessor, cx);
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
        for entry in entries {
            if is_skipped(entry, depth == 0) {
                continue;
            }
            if out.len() >= MAX_EXPLORER_ENTRIES {
                *capped = true;
                break;
            }
            let key = (
                entry.resource.root_id.clone(),
                entry.resource.relative_path.clone(),
            );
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
        match expand_key {
            None => {
                self.loading = false;
                self.load_task = None;
            }
            Some(key) => {
                self.expand_tasks.remove(&key);
            }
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
                Err((_, true)) => {
                    self.expanded_dirs.remove(&key);
                    self.dir_cache.remove(&key);
                    self.truncated_dirs.remove(&key);
                }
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

    fn prune_missing_children(&mut self, parent: &DirKey, entries: &[WorkspaceEntry]) {
        let gone: Vec<String> = self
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
            .map(|k| k.1.clone())
            .collect();
        for rel in gone {
            let key = (parent.0.clone(), rel);
            self.expanded_dirs.remove(&key);
            self.dir_cache.remove(&key);
            self.truncated_dirs.remove(&key);
        }
    }
}

fn active_project_and_runtime(
    state: &Entity<WorkbenchState>,
    cx: &gpui::App,
) -> Option<(sage_domain::project::ProjectSummary, BackendRuntime)> {
    let st = state.read(cx);
    let project = (!st.is_active_project_private())
        .then(|| st.active_project.clone())
        .flatten()?;
    Some((project, st.runtime.clone()))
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
    accessor: DirTreeAccessor<V>,
    cx: &mut Context<V>,
) -> Task<()> {
    let expected_pid = pid.clone();
    cx.spawn(async move |this, cx| {
        let results: Vec<DirRefreshEntry> = cx
            .background_executor()
            .spawn(async move { runtime.list_directories(&pid, &dirs) })
            .await;
        let _ = this.update(cx, |view, cx| {
            let tree = accessor(view);
            if tree.project_id.as_deref() != Some(expected_pid.as_str()) {
                return;
            }
            tree.apply_refresh(results, expand_key);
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
        for entry in entries
            .iter()
            .filter(|e| e.kind == "directory" && !is_skipped(e, parent.1.is_empty()))
        {
            let child = (
                entry.resource.root_id.clone(),
                entry.resource.relative_path.clone(),
            );
            if expanded_dirs.contains(&child) {
                out.push(child.clone());
                queue.push_back(child);
                added += 1;
                if added >= max_expanded {
                    break;
                }
            }
        }
    }
    out
}
