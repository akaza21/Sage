//! Filterable workspace file tree sidebar state & bounded async loaders (`F2`).
//!
//! Reuses the Explorer tree traversal helpers (`select_visible_refresh_dirs`,
//! `select_visible_refresh_subtree`) and respects the `MAX_EXPLORER_ENTRIES` (`500`) cap
//! while skipping `.git`, `node_modules`, and root `target`.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Entity, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::project::{DirectoryListing, WorkspaceEntry};

use crate::editor::{select_visible_refresh_dirs, select_visible_refresh_subtree};
use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::state::WorkbenchState;

use super::AgentRightPane;

const MAX_REFRESH_EXPANDED_DIRS: usize = 16;

type DirRefreshEntry = ((String, String), Result<DirectoryListing, (String, bool)>);

pub(super) struct FlatTreeRow {
    pub(super) entry: WorkspaceEntry,
    pub(super) depth: usize,
    pub(super) expanded: bool,
}

pub(super) struct RightPaneFileTree {
    pub(super) open: bool,
    pub(super) filter_input: Entity<InputState>,
    pub(super) loaded_project_id: Option<String>,
    expanded_dirs: HashSet<(String, String)>,
    pub(super) dir_cache: HashMap<(String, String), Vec<WorkspaceEntry>>,
    truncated_dirs: HashSet<(String, String)>,
    pub(super) flat_index: Vec<WorkspaceEntry>,
    flat_index_project: Option<String>,
    pub(super) loading: bool,
    pub(super) index_loading: bool,
    pub(super) index_error: Option<String>,
    pub(super) error: Option<String>,
    load_task: Option<Task<()>>,
    expand_tasks: HashMap<(String, String), Task<()>>,
    index_task: Option<Task<()>>,
}

impl RightPaneFileTree {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files..."));
        Self {
            open: true,
            filter_input,
            loaded_project_id: None,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            truncated_dirs: HashSet::new(),
            flat_index: Vec::new(),
            flat_index_project: None,
            loading: false,
            index_loading: false,
            index_error: None,
            error: None,
            load_task: None,
            expand_tasks: HashMap::new(),
            index_task: None,
        }
    }

    pub(super) fn subscribe_filter(
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) -> gpui::Subscription {
        cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let query = this
                    .file_tree
                    .filter_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                if !query.is_empty() {
                    this.file_tree.ensure_flat_index(&this.state, cx);
                }
                cx.notify();
            }
        })
    }

    pub(super) fn sync_for_active_project(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        let next_pid = {
            let s = state.read(cx);
            (!s.is_active_project_private())
                .then(|| s.active_project.as_ref().map(|p| p.id.clone()))
                .flatten()
        };
        if self.loaded_project_id == next_pid {
            return;
        }
        self.loaded_project_id = next_pid;
        self.expanded_dirs.clear();
        self.dir_cache.clear();
        self.truncated_dirs.clear();
        self.flat_index.clear();
        self.flat_index_project = None;
        self.error = None;
        self.load_task = None;
        self.expand_tasks.clear();
        self.index_task = None;
        self.loading = false;
        self.index_loading = false;
        self.load_roots(state, &[], cx);
    }

    pub(super) fn sync_and_reveal(
        &mut self,
        root_id: String,
        rel_path: String,
        state: &Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) {
        self.sync_for_active_project(state, cx);
        self.open = true;
        self.filter_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        let mut required: Vec<(String, String)> = vec![(root_id.clone(), String::new())];
        let mut acc = String::new();
        for seg in rel_path
            .trim()
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
        {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            let key = (root_id.clone(), acc.clone());
            self.expanded_dirs.insert(key.clone());
            required.push(key);
        }
        self.load_roots(state, &required, cx);
        cx.notify();
    }

    pub(super) fn refresh(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        self.error = None;
        self.index_error = None;
        self.flat_index.clear();
        self.flat_index_project = None;
        self.load_roots(state, &[], cx);
        let has_query = !self.filter_input.read(cx).value().trim().is_empty();
        if has_query {
            self.ensure_flat_index(state, cx);
        }
        cx.notify();
    }

    fn load_roots(
        &mut self,
        state: &Entity<WorkbenchState>,
        extra_dirs: &[(String, String)],
        cx: &mut Context<AgentRightPane>,
    ) {
        let (project, runtime) = {
            let s = state.read(cx);
            let proj = (!s.is_active_project_private())
                .then(|| s.active_project.clone())
                .flatten();
            (proj, s.runtime.clone())
        };
        let Some(project) = project else {
            self.loading = false;
            self.load_task = None;
            return;
        };
        let root_ids: Vec<String> = project.roots.iter().map(|r| r.id.clone()).collect();
        let mut dirs = select_visible_refresh_dirs(
            &root_ids,
            &self.expanded_dirs,
            &self.dir_cache,
            MAX_REFRESH_EXPANDED_DIRS,
        );
        for key in extra_dirs {
            if dirs.len() >= MAX_REFRESH_EXPANDED_DIRS {
                break;
            }
            if root_ids.iter().any(|r| r == &key.0) && !dirs.contains(key) {
                dirs.push(key.clone());
            }
        }
        self.loading = true;
        self.load_task = Some(Self::spawn_dir_refresh(
            project.id, runtime, dirs, true, None, cx,
        ));
    }

    pub(super) fn ensure_flat_index(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        let (pid, runtime) = {
            let s = state.read(cx);
            let pid = (!s.is_active_project_private())
                .then(|| s.active_project.as_ref().map(|p| p.id.clone()))
                .flatten();
            (pid, s.runtime.clone())
        };
        let Some(pid) = pid else {
            return;
        };
        if self.flat_index_project.as_deref() == Some(pid.as_str()) || self.index_loading {
            return;
        }
        self.index_loading = true;
        self.index_error = None;
        let expected_pid = pid.clone();
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.list_workspace_files_bounded(&pid) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.file_tree.loaded_project_id.as_deref() != Some(expected_pid.as_str()) {
                    return;
                }
                pane.file_tree.index_loading = false;
                pane.file_tree.index_task = None;
                match result {
                    Ok((entries, _)) => {
                        pane.file_tree.flat_index_project = Some(expected_pid);
                        pane.file_tree.flat_index = entries;
                        pane.file_tree.index_error = None;
                    }
                    Err(err) => {
                        pane.file_tree.flat_index_project = None;
                        pane.file_tree.index_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn retry_flat_index(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        self.index_error = None;
        self.flat_index_project = None;
        self.ensure_flat_index(state, cx);
        cx.notify();
    }

    fn spawn_dir_refresh(
        pid: String,
        runtime: crate::runtime::BackendRuntime,
        dirs: Vec<(String, String)>,
        is_root_load: bool,
        expand_key: Option<(String, String)>,
        cx: &mut Context<AgentRightPane>,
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
            let _ = this.update(cx, |pane, cx| {
                if pane.file_tree.loaded_project_id.as_deref() != Some(expected_pid.as_str()) {
                    return;
                }
                if is_root_load {
                    pane.file_tree.loading = false;
                    pane.file_tree.load_task = None;
                }
                if let Some(key) = expand_key {
                    pane.file_tree.expand_tasks.remove(&key);
                }
                let mut any_root_err = None;
                for (key, res) in results {
                    match res {
                        Ok(listing) => {
                            if listing.truncated {
                                pane.file_tree.truncated_dirs.insert(key.clone());
                            } else {
                                pane.file_tree.truncated_dirs.remove(&key);
                            }
                            pane.file_tree.dir_cache.insert(key, listing.entries);
                        }
                        Err((err, not_found)) => {
                            if key.1.is_empty() {
                                any_root_err = Some(err);
                            } else if not_found {
                                pane.file_tree.expanded_dirs.remove(&key);
                                pane.file_tree.dir_cache.remove(&key);
                                pane.file_tree.truncated_dirs.remove(&key);
                            }
                        }
                    }
                }
                if is_root_load {
                    pane.file_tree.error = any_root_err;
                }
                cx.notify();
            });
        })
    }

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<AgentRightPane>,
    ) {
        let key = (root_id, rel_path);
        if self.expanded_dirs.remove(&key) {
            self.expand_tasks.remove(&key);
            cx.notify();
            return;
        }
        self.expanded_dirs.insert(key.clone());
        let (pid, runtime) = {
            let s = state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.clone(),
            )
        };
        let Some(pid) = pid else {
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

    pub(super) fn collect_rows(
        &self,
        root_id: &str,
        rel_path: &str,
        depth: usize,
        out: &mut Vec<FlatTreeRow>,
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
            out.push(FlatTreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded {
                self.collect_rows(&key.0, &key.1, depth + 1, out, capped);
            }
        }
    }
}
