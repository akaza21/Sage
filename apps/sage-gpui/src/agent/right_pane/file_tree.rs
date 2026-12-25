//! Filterable workspace file tree sidebar state & bounded async loaders (`F2`).
//!
//! Embeds the shared Editor [`DirTreeCache`] (visible-subtree refresh, deleted-folder pruning,
//! `MAX_EXPLORER_ENTRIES` cap, `.git` / `node_modules` / root `target` skips) and adds the
//! Agent-only flat filter index.

use gpui::{Context, Entity, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::project::WorkspaceEntry;

use crate::editor::dir_tree::{DirTreeCache, RootErrorPolicy};
use crate::state::WorkbenchState;

use super::AgentRightPane;

pub(super) struct RightPaneFileTree {
    pub(super) filter_input: Entity<InputState>,
    pub(super) tree: DirTreeCache,
    pub(super) flat_index: Vec<WorkspaceEntry>,
    flat_index_project: Option<String>,
    pub(super) index_loading: bool,
    pub(super) index_error: Option<String>,
    index_task: Option<Task<()>>,
}

fn pane_tree(pane: &mut AgentRightPane) -> &mut DirTreeCache {
    &mut pane.file_tree.tree
}

impl RightPaneFileTree {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
        Self {
            filter_input,
            tree: DirTreeCache::new(RootErrorPolicy::StickyUntilRootReload),
            flat_index: Vec::new(),
            flat_index_project: None,
            index_loading: false,
            index_error: None,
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
        if self.tree.project_id() == next_pid.as_deref() {
            return;
        }
        self.tree.reset(next_pid);
        self.flat_index.clear();
        self.flat_index_project = None;
        self.index_task = None;
        self.index_loading = false;
        self.tree.load_roots(state, &[], pane_tree, cx);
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
        self.filter_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        let required = self.tree.expand_path(&root_id, &rel_path);
        self.tree.load_roots(state, &required, pane_tree, cx);
        cx.notify();
    }

    pub(super) fn refresh(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        self.index_error = None;
        self.flat_index.clear();
        self.flat_index_project = None;
        self.tree.load_roots(state, &[], pane_tree, cx);
        let has_query = !self.filter_input.read(cx).value().trim().is_empty();
        if has_query {
            self.ensure_flat_index(state, cx);
        }
        cx.notify();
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
                if pane.file_tree.tree.project_id() != Some(expected_pid.as_str()) {
                    return;
                }
                pane.file_tree.index_loading = false;
                pane.file_tree.index_task = None;
                match result {
                    Ok(Some((entries, _))) => {
                        pane.file_tree.flat_index_project = Some(expected_pid);
                        pane.file_tree.flat_index = entries;
                        pane.file_tree.index_error = None;
                    }
                    failed => {
                        pane.file_tree.flat_index_project = None;
                        pane.file_tree.index_error = Some(failed.err().map_or_else(
                            || "Listing the files was interrupted. Try again.".into(),
                            |err| err.to_string(),
                        ));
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

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<AgentRightPane>,
    ) {
        let target = {
            let s = state.read(cx);
            s.active_project
                .as_ref()
                .map(|p| (p.id.clone(), s.runtime.clone()))
        };
        self.tree
            .toggle_dir((root_id, rel_path), target, pane_tree, cx);
        cx.notify();
    }
}
