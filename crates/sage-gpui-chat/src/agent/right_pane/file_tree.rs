//! Filterable workspace file tree sidebar state & bounded async loaders (`F2`).
//!
//! Embeds the shared Editor [`DirTreeCache`] (visible-subtree refresh, deleted-folder pruning,
//! `MAX_EXPLORER_ENTRIES` cap, `.git` / `node_modules` / root `target` skips) and adds the
//! Agent-only flat filter index.

use gpui::{
    App, Context, Entity, FocusHandle, KeyDownEvent, ScrollHandle, Task, Window, prelude::*,
};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::editor_shared::dir_tree::{DirTreeCache, RootErrorPolicy, TreeRow};
use sage_gpui_core::runtime::MAX_EXPLORER_ENTRIES;
use sage_gpui_core::state::WorkbenchState;

use super::AgentRightPane;

const ROWS_PER_PAGE_KEY: usize = 10;

pub(super) struct RightPaneFileTree {
    pub(super) focus: FocusHandle,
    pub(super) selected: Option<(usize, ResourceRef)>,
    pub(super) refresh_focus: FocusHandle,
    scrolls: [ScrollHandle; 2],
    pub(super) filter_input: Entity<InputState>,
    pub(super) tree: DirTreeCache,
    git_revision: u64,
    pub(super) flat_index: Vec<WorkspaceEntry>,
    flat_index_project: Option<String>,
    pub(super) index_loading: bool,
    pub(super) index_error: Option<String>,
    index_task: Option<Task<()>>,
}

fn pane_tree(pane: &mut AgentRightPane) -> &mut DirTreeCache {
    &mut pane.file_tree.tree
}

pub(super) fn browsable_project(state: &WorkbenchState) -> Option<String> {
    let project = state.active_project.as_ref()?;
    (!state.is_active_project_private()).then(|| project.id.clone())
}

impl RightPaneFileTree {
    pub(super) fn query(&self, cx: &App) -> String {
        self.filter_input.read(cx).value().trim().to_lowercase()
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
        Self {
            focus: cx.focus_handle().tab_stop(true),
            refresh_focus: cx.focus_handle(),
            selected: None,
            scrolls: Default::default(),
            filter_input,
            tree: DirTreeCache::new(RootErrorPolicy::StickyUntilRootReload),
            git_revision: 0,
            flat_index: Vec::new(),
            flat_index_project: None,
            index_loading: false,
            index_error: None,
            index_task: None,
        }
    }

    pub(super) fn scroll(&self, query: &str) -> &ScrollHandle {
        &self.scrolls[usize::from(!query.is_empty())]
    }

    pub(super) fn rows(&self, state: &WorkbenchState, query: &str) -> (Vec<TreeRow>, bool) {
        let (mut rows, mut hit_cap) = (Vec::new(), false);
        if query.is_empty() {
            let project = state.active_project.as_ref();
            for root in project.iter().flat_map(|project| &project.roots) {
                self.tree.collect_rows(&root.id, &mut rows, &mut hit_cap);
            }
        } else {
            let matches = (self.flat_index.iter())
                .filter(|file| file.resource.relative_path.to_lowercase().contains(query))
                .take(MAX_EXPLORER_ENTRIES);
            rows.extend(matches.map(|file| TreeRow {
                entry: file.clone(),
                depth: 0,
                expanded: false,
            }));
        }
        (rows, hit_cap)
    }

    pub(super) fn selected_row(&self, rows: &[TreeRow]) -> usize {
        let Some((before, file)) = &self.selected else {
            return 0;
        };
        rows.iter()
            .position(|row| row.entry.resource == *file)
            .unwrap_or_else(|| (*before).min(rows.len().saturating_sub(1)))
    }

    pub(super) fn press_key(
        &mut self,
        state: &Entity<WorkbenchState>,
        event: &KeyDownEvent,
        cx: &mut Context<AgentRightPane>,
    ) -> bool {
        let query = self.query(cx);
        let (rows, _) = self.rows(state.read(cx), &query);
        let at = self.selected_row(&rows);
        let Some(row) = rows
            .get(at)
            .filter(|_| !event.keystroke.modifiers.modified())
        else {
            return false;
        };
        let last = rows.len() - 1;
        let next = match event.keystroke.key.as_str() {
            "down" => at + 1,
            "up" => at.saturating_sub(1),
            "pagedown" => at + ROWS_PER_PAGE_KEY,
            "pageup" => at.saturating_sub(ROWS_PER_PAGE_KEY),
            "home" => 0,
            "end" => last,
            "right" if row.expanded => at + 1,
            "left" if !row.expanded => rows[..at]
                .iter()
                .rposition(|above| above.depth < row.depth)
                .unwrap_or(at),
            "left" | "right" => {
                if row.entry.kind == "directory" {
                    let folder = row.entry.resource.clone();
                    self.toggle_dir(state, folder.root_id, folder.relative_path, cx);
                }
                at
            }
            _ => return false,
        };
        let next = next.min(last);
        self.selected = Some((next, rows[next].entry.resource.clone()));
        self.scroll(&query).scroll_to_item(next);
        cx.notify();
        true
    }

    pub(super) fn subscribe_filter(
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) -> gpui::Subscription {
        cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.file_tree.selected = None;
                if !this.file_tree.query(cx).is_empty() {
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
        let next_pid = browsable_project(state.read(cx));
        let revision = state.read(cx).git_revision;
        let files_changed = std::mem::replace(&mut self.git_revision, revision) != revision;
        if self.tree.project_id() == next_pid.as_deref() {
            if files_changed {
                self.tree.load_roots(state, &[], pane_tree, cx);
                self.read_flat_index_again(state, cx);
            }
            return;
        }
        self.tree.reset(next_pid);
        self.selected = None;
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
        self.flat_index.clear();
        self.tree
            .load_roots_with_force(state, &[], true, pane_tree, cx);
        self.read_flat_index_again(state, cx);
        cx.notify();
    }

    fn read_flat_index_again(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        self.index_error = None;
        self.index_task = None;
        self.index_loading = false;
        self.flat_index_project = None;
        if !self.query(cx).is_empty() {
            self.ensure_flat_index(state, cx);
        }
    }

    pub(super) fn ensure_flat_index(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<AgentRightPane>,
    ) {
        let Some(pid) = browsable_project(state.read(cx)) else {
            return;
        };
        let runtime = state.read(cx).runtime.clone();
        if self.flat_index_project.as_deref() == Some(pid.as_str()) || self.index_loading {
            return;
        }
        self.index_loading = true;
        self.index_error = None;
        let expected_pid = pid.clone();
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let result =
                cx.background_spawn(async move { runtime.list_workspace_files_bounded(&pid) });
            let result = result.await;
            let _ = this.update(cx, |pane, cx| {
                let files = &mut pane.file_tree;
                if files.tree.project_id() != Some(expected_pid.as_str()) {
                    return;
                }
                files.index_loading = false;
                files.index_task = None;
                match result {
                    Ok(Some((entries, _))) => {
                        files.flat_index_project = Some(expected_pid);
                        files.flat_index = entries;
                        files.index_error = None;
                    }
                    failed => {
                        files.flat_index_project = None;
                        files.index_error = Some(failed.err().map_or_else(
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
        self.read_flat_index_again(state, cx);
        cx.notify();
    }

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<AgentRightPane>,
    ) {
        let s = state.read(cx);
        let project = s.active_project.as_ref();
        let target = project.map(|project| (project.id.clone(), s.runtime.clone()));
        self.tree
            .toggle_dir((root_id, rel_path), target, pane_tree, cx);
        cx.notify();
    }
}
