//! Async workspace file explorer panel for Pure Editor Mode with multi-root headers & CRUD.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    Context, Entity, FocusHandle, Task, UniformListScrollHandle, Window, actions, prelude::*,
};
use gpui_component::input::InputState;
use sage_domain::resource::ResourceRef;
use sage_repo_state::WatchDirtyDirs;
use sage_workbench_store::EditorValue;

use crate::state::{GitStatusTone, WorkbenchState, git_status_badge};

use super::dir_tree::{DirTreeCache, RootErrorPolicy, TreeRow};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_explorer_move::{folder_of, top_folder};

actions!(
    sage_editor,
    [
        OpenToTheSide,
        CutFile,
        CopyFile,
        PasteFile,
        RenameFile,
        DeleteEntry,
        CopyFilePath,
        RevealFile
    ]
);

pub(super) const CHANGE_INSIDE: &str = "•";

#[derive(Clone)]
pub(super) enum ExplorerCrudMode {
    NewFile(ResourceRef),
    NewFolder(ResourceRef),
    Rename(ResourceRef),
}

pub(super) struct HeldFile {
    pub(super) file: ResourceRef,
    pub(super) is_copy: bool,
}

pub(super) struct FolderLanding {
    pub(super) folder: ResourceRef,
    pub(super) moves: bool,
}

pub(super) enum ExplorerRow {
    Folder(String),
    Entry(TreeRow),
    Limit,
}

impl ExplorerRow {
    pub(super) fn as_entry(&self) -> Option<&TreeRow> {
        match self {
            Self::Entry(row) => Some(row),
            Self::Folder(_) | Self::Limit => None,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct RowsCacheKey {
    pub(super) tree_revision: u64,
    pub(super) project_id: Option<String>,
    pub(super) root_count: usize,
    pub(super) is_private: bool,
    pub(super) selected: Option<ResourceRef>,
    pub(super) filter: String,
}

#[derive(Default)]
pub(super) struct CachedExplorerRows {
    pub(super) key: RowsCacheKey,
    pub(super) rows: Arc<Vec<ExplorerRow>>,
}

pub(super) struct ExplorerState {
    pub(super) focus: FocusHandle,
    pub(super) question_focus: FocusHandle,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) landing: Option<FolderLanding>,
    pub(super) next_scroll: Option<Task<()>>,
    pub(super) held_file: Option<HeldFile>,
    pub(super) file_to_compare: Option<ResourceRef>,
    pub(super) tree: DirTreeCache,
    pub(super) files_open: bool,
    pub(super) selected_resource: Option<ResourceRef>,
    pub(super) crud_input: Entity<InputState>,
    pub(super) crud_mode: Option<ExplorerCrudMode>,
    pub(super) confirm_trash: Option<(ResourceRef, bool)>,
    pub(super) pending_crud_value: Option<String>,
    pub(super) focus_crud_pending: bool,
    pub(super) crud_busy: bool,
    pub(super) crud_task: Option<Task<()>>,
    last_settings_rev: u64,
    last_git_rev: u64,
    last_explorer_rev: u64,
    pub(super) cached_rows: RefCell<CachedExplorerRows>,
    changes: HashMap<ResourceRef, (&'static str, GitStatusTone)>,
}

fn explorer_tree(rail: &mut EditorRail) -> &mut DirTreeCache {
    &mut rail.explorer.tree
}

impl ExplorerState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let crud_input = cx.new(|cx| InputState::new(window, cx).placeholder("Name…"));
        Self {
            focus: cx.focus_handle(),
            question_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            landing: None,
            next_scroll: None,
            held_file: None,
            file_to_compare: None,
            tree: DirTreeCache::new(RootErrorPolicy::ClearOnAnyListing),
            files_open: true,
            selected_resource: None,
            crud_input,
            crud_mode: None,
            confirm_trash: None,
            pending_crud_value: None,
            focus_crud_pending: false,
            crud_busy: false,
            crud_task: None,
            last_settings_rev: 0,
            last_git_rev: 0,
            last_explorer_rev: 0,
            cached_rows: RefCell::default(),
            changes: HashMap::new(),
        }
    }

    /// A folder with changes in it takes a dot in the color of a changed file.
    pub(super) fn read_changes(&mut self, state: &WorkbenchState) {
        self.changes.clear();
        if state.editor_settings.get("git.decorations") != Some(&EditorValue::Bool(true)) {
            return;
        }
        let roots = state.repositories.roots.iter();
        for change in roots.flat_map(|root| &root.changes) {
            let badge = git_status_badge(&change.worktree_status, &change.index_status);
            let mut folder = folder_of(&change.resource);
            while !folder.relative_path.is_empty() && !self.changes.contains_key(&folder) {
                let parent = folder_of(&folder);
                self.changes
                    .insert(folder, (CHANGE_INSIDE, GitStatusTone::Warning));
                folder = parent;
            }
            self.changes.insert(change.resource.clone(), badge);
        }
    }

    pub(super) fn change_of(&self, entry: &ResourceRef) -> Option<(&'static str, GitStatusTone)> {
        self.changes.get(entry).copied()
    }

    pub(super) fn resolve_create_parent(
        &self,
        state: &Entity<WorkbenchState>,
        cx: &Context<EditorRail>,
    ) -> Option<ResourceRef> {
        let project = state.read(cx).active_project.as_ref()?;
        match &self.selected_resource {
            Some(selected) if self.tree.is_dir(selected) => Some(selected.clone()),
            Some(selected) => Some(folder_of(selected)),
            None => project.roots.first().map(|root| top_folder(&root.id)),
        }
    }

    pub(super) fn open_selected_beside(
        &self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        let selected = self.selected_resource.as_ref();
        if let Some(file) = selected.filter(|selected| !self.tree.is_dir(selected)) {
            state.update(cx, |state, cx| {
                state.open_on_other_side(cx, |state, cx| state.open_file_tab(file.clone(), cx));
            });
        }
    }

    pub(super) fn collapse_all(&mut self, cx: &mut Context<EditorRail>) {
        self.tree.collapse_all();
        cx.notify();
    }

    pub(super) fn reset_for_project(
        &mut self,
        state: &Entity<WorkbenchState>,
        pid: Option<String>,
        cx: &mut Context<EditorRail>,
    ) {
        self.selected_resource = None;
        self.held_file = None;
        self.file_to_compare = None;
        self.crud_mode = None;
        self.confirm_trash = None;
        let st = state.read(cx);
        self.last_settings_rev = st.editor_settings_revision;
        self.last_git_rev = st.git_revision;
        self.last_explorer_rev = st.explorer_revision;
        self.tree.reset(pid);
        self.tree.load_roots(state, &[], explorer_tree, cx);
    }

    pub(super) fn refresh(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        let (pid, runtime, settings_rev, git_rev, exp_rev) = {
            let st = state.read(cx);
            let pid = (!st.is_active_project_private())
                .then(|| st.active_project.as_ref().map(|p| p.id.clone()))
                .flatten();
            (
                pid,
                st.runtime.clone(),
                st.editor_settings_revision,
                st.git_revision,
                st.explorer_revision,
            )
        };
        let settings_changed =
            std::mem::replace(&mut self.last_settings_rev, settings_rev) != settings_rev;
        let git_rev_changed = std::mem::replace(&mut self.last_git_rev, git_rev) != git_rev;
        let exp_rev_changed = std::mem::replace(&mut self.last_explorer_rev, exp_rev) != exp_rev;
        let Some(pid) = pid else {
            self.tree.load_roots(state, &[], explorer_tree, cx);
            cx.notify();
            return;
        };
        if runtime.host_for_project(&pid).is_remote() {
            if (self.tree.is_empty() && !self.tree.is_loading())
                || settings_changed
                || git_rev_changed
            {
                self.tree.load_roots(state, &[], explorer_tree, cx);
            }
            cx.notify();
            return;
        }
        let repo_state = runtime.repo_state();
        let dirty = repo_state.take_dirty_explorer_dirs(&pid);
        let complete_watch = repo_state.is_watching_complete(&pid);
        if (self.tree.is_empty() && !self.tree.is_loading()) || settings_changed || !complete_watch
        {
            self.tree.load_roots(state, &[], explorer_tree, cx);
        } else if exp_rev_changed || !matches!(dirty, WatchDirtyDirs::None) {
            self.tree.refresh_dirty(state, dirty, explorer_tree, cx);
        }
        cx.notify();
    }

    pub(super) fn force_refresh(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if let Some((pid, runtime)) = project_and_runtime(state, cx)
            && runtime.host_for_project(&pid).is_local()
        {
            let _ = runtime.repo_state().take_dirty_explorer_dirs(&pid);
        }
        let st = state.read(cx);
        self.last_settings_rev = st.editor_settings_revision;
        self.last_git_rev = st.git_revision;
        self.last_explorer_rev = st.explorer_revision;
        self.tree
            .load_roots_with_force(state, &[], true, explorer_tree, cx);
        cx.notify();
    }

    /// Expands every ancestor folder of `res` and reloads the tree so `res` is listed.
    pub(super) fn reveal(
        &mut self,
        state: &Entity<WorkbenchState>,
        res: &ResourceRef,
        cx: &mut Context<EditorRail>,
    ) {
        let folder = folder_of(res).relative_path;
        let required = self.tree.expand_path(&res.root_id, &folder);
        self.tree.load_roots(state, &required, explorer_tree, cx);
        cx.notify();
    }

    /// Expands `rel_path` itself (not only its parent) and selects it in Editor Explorer.
    pub(super) fn reveal_folder(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<EditorRail>,
    ) {
        let clean = rel_path.trim().trim_matches('/').to_owned();
        let required = self.tree.expand_path(&root_id, &clean);
        self.files_open = true;
        self.selected_resource = (!clean.is_empty()).then_some(ResourceRef {
            root_id,
            relative_path: clean,
        });
        self.tree.load_roots(state, &required, explorer_tree, cx);
        cx.notify();
    }

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<EditorRail>,
    ) {
        let target = project_and_runtime(state, cx);
        self.tree
            .toggle_dir((root_id, rel_path), target, explorer_tree, cx);
        cx.notify();
    }
}

impl EditorRail {
    pub(super) fn sync_pending_explorer_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).pending_editor_explorer.is_none() {
            return;
        }
        let Some(target) = self
            .state
            .update(cx, |s, _| s.pending_editor_explorer.take())
        else {
            return;
        };
        self.explorer.files_open = true;
        let has_folder = target.is_some();
        if let Some((root_id, rel_path)) = target {
            self.explorer
                .reveal_folder(&self.state, root_id, rel_path, cx);
        }
        cx.defer_in(window, move |this, window, cx| {
            if has_folder {
                window.focus(&this.explorer.focus, cx);
                this.explorer.files_open = true;
                cx.notify();
            } else {
                this.focus_files(window, cx);
            }
        });
    }
}
