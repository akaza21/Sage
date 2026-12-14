//! Async workspace file explorer panel for Pure Editor Mode with multi-root headers & CRUD.

use std::collections::{HashMap, HashSet, VecDeque};

use gpui::{Context, Entity, Task, Window, prelude::*};
use gpui_component::input::InputState;
use sage_domain::project::{DirectoryListing, WorkspaceEntry};
use sage_domain::resource::ResourceRef;

use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::state::WorkbenchState;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_rows::TreeRow;

#[derive(Clone)]
pub(super) enum ExplorerCrudMode {
    NewFile(ResourceRef),
    NewFolder(ResourceRef),
    Rename(ResourceRef),
}

const MAX_REFRESH_EXPANDED_DIRS: usize = 16;
type DirRefreshEntry = ((String, String), Result<DirectoryListing, (String, bool)>);

pub fn select_visible_refresh_subtree(
    seeds: &[(String, String)],
    expanded_dirs: &HashSet<(String, String)>,
    dir_cache: &HashMap<(String, String), Vec<WorkspaceEntry>>,
    max_expanded: usize,
) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(seeds.len() + max_expanded.min(expanded_dirs.len()));
    let mut queue = VecDeque::new();
    for seed in seeds {
        out.push(seed.clone());
        queue.push_back(seed.clone());
    }
    let mut added_expanded = 0usize;
    while let Some(parent) = queue.pop_front() {
        if added_expanded >= max_expanded {
            break;
        }
        let Some(entries) = dir_cache.get(&parent) else {
            continue;
        };
        for entry in entries {
            if entry.kind != "directory"
                || matches!(entry.name.as_str(), ".git" | "node_modules")
                || (parent.1.is_empty() && entry.name == "target")
            {
                continue;
            }
            let child = (
                entry.resource.root_id.clone(),
                entry.resource.relative_path.clone(),
            );
            if expanded_dirs.contains(&child) {
                out.push(child.clone());
                queue.push_back(child);
                added_expanded += 1;
                if added_expanded >= max_expanded {
                    break;
                }
            }
        }
    }
    out
}

pub fn select_visible_refresh_dirs(
    root_ids: &[String],
    expanded_dirs: &HashSet<(String, String)>,
    dir_cache: &HashMap<(String, String), Vec<WorkspaceEntry>>,
    max_expanded: usize,
) -> Vec<(String, String)> {
    let seeds: Vec<(String, String)> = root_ids
        .iter()
        .map(|rid| (rid.clone(), String::new()))
        .collect();
    select_visible_refresh_subtree(&seeds, expanded_dirs, dir_cache, max_expanded)
}

pub(super) struct ExplorerState {
    pub(super) loaded_project_id: Option<String>,
    pub(super) selected_resource: Option<ResourceRef>,
    pub(super) crud_input: Entity<InputState>,
    pub(super) crud_mode: Option<ExplorerCrudMode>,
    pub(super) confirm_trash: Option<(ResourceRef, bool)>,
    pub(super) pending_crud_value: Option<String>,
    pub(super) focus_crud_pending: bool,
    pub(super) crud_busy: bool,
    pub(super) crud_task: Option<Task<()>>,
    expanded_dirs: HashSet<(String, String)>,
    dir_cache: HashMap<(String, String), Vec<WorkspaceEntry>>,
    truncated_dirs: HashSet<(String, String)>,
    pub(super) explorer_error: Option<String>,
    pub(super) loading: bool,
    load_task: Option<Task<()>>,
    expand_tasks: HashMap<(String, String), Task<()>>,
}

impl ExplorerState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let crud_input = cx.new(|cx| InputState::new(window, cx).placeholder("Name…"));
        Self {
            loaded_project_id: None,
            selected_resource: None,
            crud_input,
            crud_mode: None,
            confirm_trash: None,
            pending_crud_value: None,
            focus_crud_pending: false,
            crud_busy: false,
            crud_task: None,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            truncated_dirs: HashSet::new(),
            explorer_error: None,
            loading: false,
            load_task: None,
            expand_tasks: HashMap::new(),
        }
    }

    pub(super) fn resolve_create_parent(
        &self,
        state: &Entity<WorkbenchState>,
        cx: &Context<EditorRail>,
    ) -> Option<ResourceRef> {
        let st = state.read(cx);
        let project = st.active_project.as_ref()?;
        if let Some(sel) = &self.selected_resource {
            let is_dir = self
                .dir_cache
                .values()
                .flatten()
                .any(|e| e.resource == *sel && e.kind == "directory");
            if is_dir {
                return Some(sel.clone());
            }
            let parent_rel = sel
                .relative_path
                .rsplit_once('/')
                .map_or("", |(p, _)| p)
                .to_owned();
            return Some(ResourceRef {
                root_id: sel.root_id.clone(),
                relative_path: parent_rel,
            });
        }
        project.roots.first().map(|r| ResourceRef {
            root_id: r.id.clone(),
            relative_path: String::new(),
        })
    }

    pub(super) fn collapse_all(&mut self, cx: &mut Context<EditorRail>) {
        self.expanded_dirs.clear();
        self.expand_tasks.clear();
        cx.notify();
    }

    pub(super) fn reset_for_project(
        &mut self,
        state: &Entity<WorkbenchState>,
        pid: Option<String>,
        cx: &mut Context<EditorRail>,
    ) {
        self.loaded_project_id = pid;
        self.selected_resource = None;
        self.crud_mode = None;
        self.confirm_trash = None;
        self.expanded_dirs.clear();
        self.dir_cache.clear();
        self.truncated_dirs.clear();
        self.explorer_error = None;
        self.load_task = None;
        self.expand_tasks.clear();
        self.loading = false;
        self.load_roots(state, cx);
    }

    pub(super) fn refresh(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        self.explorer_error = None;
        self.load_roots(state, cx);
        cx.notify();
    }

    fn spawn_dir_refresh(
        pid: String,
        runtime: crate::runtime::BackendRuntime,
        dirs: Vec<(String, String)>,
        is_root_load: bool,
        expand_key: Option<(String, String)>,
        cx: &mut Context<EditorRail>,
    ) -> Task<()> {
        let expected_pid = pid.clone();
        cx.spawn(async move |this, cx| {
            let results: Vec<DirRefreshEntry> = cx
                .background_executor()
                .spawn(async move {
                    dirs.into_iter()
                        .map(|(rid, rel)| {
                            let res = runtime.list_directory(&pid, &rid, &rel).map_err(|e| {
                                let not_found = matches!(
                                    &e,
                                    sage_core::error::AppError::Io(io)
                                        if io.kind() == std::io::ErrorKind::NotFound
                                );
                                (e.to_string(), not_found)
                            });
                            ((rid, rel), res)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.explorer.loaded_project_id.as_deref() != Some(expected_pid.as_str()) {
                    return;
                }
                if is_root_load {
                    rail.explorer.loading = false;
                    rail.explorer.load_task = None;
                }
                if let Some(key) = expand_key {
                    rail.explorer.expand_tasks.remove(&key);
                }
                let mut any_root_error = None;
                let mut any_ok = false;
                for (key, res) in results {
                    match res {
                        Ok(listing) => {
                            any_ok = true;
                            if listing.truncated {
                                rail.explorer.truncated_dirs.insert(key.clone());
                            } else {
                                rail.explorer.truncated_dirs.remove(&key);
                            }
                            rail.explorer.dir_cache.insert(key, listing.entries);
                        }
                        Err((err, not_found)) => {
                            if key.1.is_empty() {
                                any_root_error = Some(err);
                            } else if not_found {
                                rail.explorer.expanded_dirs.remove(&key);
                                rail.explorer.dir_cache.remove(&key);
                                rail.explorer.truncated_dirs.remove(&key);
                            }
                        }
                    }
                }
                if is_root_load {
                    rail.explorer.explorer_error = any_root_error;
                } else if any_ok {
                    rail.explorer.explorer_error = None;
                }
                cx.notify();
            });
        })
    }

    fn load_roots(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        let (project, runtime) = {
            let st = state.read(cx);
            let proj = (!st.is_active_project_private())
                .then(|| st.active_project.clone())
                .flatten();
            (proj, st.runtime.clone())
        };
        let Some(project) = project else {
            self.loading = false;
            self.load_task = None;
            return;
        };
        let root_ids: Vec<String> = project.roots.iter().map(|r| r.id.clone()).collect();
        let dirs = select_visible_refresh_dirs(
            &root_ids,
            &self.expanded_dirs,
            &self.dir_cache,
            MAX_REFRESH_EXPANDED_DIRS,
        );
        self.loading = true;
        self.load_task = Some(Self::spawn_dir_refresh(
            project.id, runtime, dirs, true, None, cx,
        ));
    }

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<EditorRail>,
    ) {
        let key = (root_id, rel_path);
        if self.expanded_dirs.remove(&key) {
            self.expand_tasks.remove(&key);
            cx.notify();
            return;
        }
        self.expanded_dirs.insert(key.clone());
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            cx.notify();
            return;
        };
        let dirs = select_visible_refresh_subtree(
            std::slice::from_ref(&key),
            &self.expanded_dirs,
            &self.dir_cache,
            MAX_REFRESH_EXPANDED_DIRS,
        );
        let task = Self::spawn_dir_refresh(pid, runtime, dirs, false, Some(key.clone()), cx);
        self.expand_tasks.insert(key, task);
        cx.notify();
    }

    pub(super) fn collect_tree_rows(
        &self,
        root_id: &str,
        rel_path: &str,
        depth: usize,
        out: &mut Vec<TreeRow>,
        capped: &mut bool,
    ) {
        if out.len() >= MAX_EXPLORER_ENTRIES || depth > 12 {
            if out.len() >= MAX_EXPLORER_ENTRIES {
                *capped = true;
            }
            return;
        }
        let dir_key = (root_id.to_owned(), rel_path.to_owned());
        if self.truncated_dirs.contains(&dir_key) {
            *capped = true;
        }
        let Some(entries) = self.dir_cache.get(&dir_key) else {
            return;
        };
        for entry in entries {
            if matches!(entry.name.as_str(), ".git" | "node_modules")
                || (depth == 0 && entry.name == "target")
            {
                continue;
            }
            if out.len() >= MAX_EXPLORER_ENTRIES {
                *capped = true;
                break;
            }
            let is_dir = entry.kind == "directory";
            let key = (
                entry.resource.root_id.clone(),
                entry.resource.relative_path.clone(),
            );
            let expanded = is_dir && self.expanded_dirs.contains(&key);
            out.push(TreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded {
                self.collect_tree_rows(&key.0, &key.1, depth + 1, out, capped);
            }
        }
    }
}
