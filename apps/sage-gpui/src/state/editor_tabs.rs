//! Bounded Editor tab strip (`File | Diff | Settings` only) and `EditorReviewState` bridge.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewFile, EditorReviewIntent, EditorReviewOrigin,
    EnterEditorReviewPayload, reduce_editor_review,
};

use super::{
    ActiveOverlay, ChatScrollMemory, EditorOriginChat, EditorTab, EditorTabKind, MAX_EDITOR_TABS,
    SavedChatScroll, WorkbenchState,
};

impl WorkbenchState {
    /// Evicts the oldest clean, non-Settings tab if at capacity; refuses if all tabs are dirty.
    fn ensure_editor_tab_slot(&mut self) -> bool {
        if self.editor_tabs.len() < MAX_EDITOR_TABS {
            return true;
        }
        if let Some(idx) = self.editor_tabs.iter().position(|tab| match &tab.kind {
            EditorTabKind::File { dirty, .. } => !dirty,
            EditorTabKind::Diff { .. } => true,
            EditorTabKind::Settings => false,
        }) {
            self.editor_tabs.remove(idx);
            true
        } else {
            self.push_toast(
                "All open tabs have unsaved edits. Save or close a tab first.",
                true,
            );
            false
        }
    }

    pub fn open_file_tab(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.push_toast("Open a project before opening a file.", true);
            cx.notify();
            return;
        };
        self.open_file_tab_for_project(project_id, resource, cx);
    }

    pub fn open_file_tab_for_project(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        self.open_file_tab_for_project_checked(project_id, resource, cx);
    }

    fn open_file_tab_for_project_checked(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = format!(
            "file:{project_id}:{}:{}",
            resource.root_id, resource.relative_path
        );
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
            let title = resource
                .relative_path
                .rsplit('/')
                .next()
                .unwrap_or(&resource.relative_path)
                .to_owned();
            self.editor_tabs.push(EditorTab {
                id: id.clone(),
                title,
                kind: EditorTabKind::File {
                    project_id,
                    resource,
                    dirty: false,
                },
            });
        }
        self.active_editor_tab_id = Some(id);
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.ensure_nav_history_seeded();
            self.record_current_nav_entry();
            cx.notify();
        } else {
            self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Editor, cx);
        }
        true
    }

    pub fn open_diff_tab(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.push_toast("Open a project before opening a diff.", true);
            cx.notify();
            return;
        };
        self.open_diff_tab_for_project(project_id, resource, cx);
    }

    pub fn open_diff_tab_for_project(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        let id = format!(
            "diff:{project_id}:{}:{}",
            resource.root_id, resource.relative_path
        );
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return;
            }
            let name = resource
                .relative_path
                .rsplit('/')
                .next()
                .unwrap_or(&resource.relative_path)
                .to_owned();
            self.editor_tabs.push(EditorTab {
                id: id.clone(),
                title: format!("{name} (Diff)"),
                kind: EditorTabKind::Diff {
                    project_id,
                    resource,
                    title_suffix: "Diff".into(),
                },
            });
        }
        self.active_editor_tab_id = Some(id);
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.ensure_nav_history_seeded();
            self.record_current_nav_entry();
            cx.notify();
        } else {
            self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Editor, cx);
        }
    }

    /// Opens Settings: modal in Agent mode, or Settings tab in Editor mode (`AGENTS.md` invariant).
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        match self.window_mode {
            WorkbenchWindowMode::Agent => {
                self.overlay = Some(ActiveOverlay::SettingsModal);
            }
            WorkbenchWindowMode::Editor => {
                let id = "settings".to_owned();
                if !self.editor_tabs.iter().any(|t| t.id == id) {
                    if !self.ensure_editor_tab_slot() {
                        cx.notify();
                        return;
                    }
                    self.editor_tabs.push(EditorTab {
                        id: id.clone(),
                        title: "Settings".into(),
                        kind: EditorTabKind::Settings,
                    });
                }
                self.active_editor_tab_id = Some(id);
            }
        }
        cx.notify();
    }

    pub fn close_editor_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.editor_tabs.iter().position(|t| t.id == tab_id) {
            self.editor_tabs.remove(pos);
            if self.active_editor_tab_id.as_deref() == Some(tab_id) {
                self.active_editor_tab_id = self
                    .editor_tabs
                    .get(pos.saturating_sub(1))
                    .or_else(|| self.editor_tabs.first())
                    .map(|t| t.id.clone());
            }
            cx.notify();
        }
    }

    pub(crate) fn resolve_chat_title(&self, chat_id: Option<&str>) -> String {
        let raw = chat_id
            .and_then(|cid| {
                self.chat_pages
                    .get(cid)
                    .map(|l| l.page.title.as_str().to_owned())
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        self.all_chat_containers()
                            .flat_map(|p| p.rail_chats.iter())
                            .find(|c| c.id == cid)
                            .map(|c| c.title.clone())
                    })
            })
            .unwrap_or_default();
        crate::shell::display_chat_title(&raw)
    }

    /// Prepares the originating Agent chat and scroll anchor before transitioning to Editor mode.
    fn prepare_editor_origin_from_chat(&self, cx: &gpui::App) -> Option<EditorOriginChat> {
        if self.window_mode != WorkbenchWindowMode::Agent {
            return None;
        }
        let (Some(project), Some(chat_id)) =
            (self.active_project.as_ref(), self.active_chat_id.as_ref())
        else {
            return None;
        };
        let saved = ChatScrollMemory::last_for_chat(chat_id, cx);
        Some(EditorOriginChat {
            project_id: project.id.clone(),
            chat_id: chat_id.clone(),
            chat_title: self.resolve_chat_title(Some(chat_id)),
            scroll_y: saved.map(|s| s.scroll_y),
            following: saved.is_none_or(|s| s.following),
        })
    }

    /// Unified file-open path (`F1`): opens `resource` as an Editor `File` tab (recording the
    /// originating Agent chat and scroll anchor when invoked from Agent mode).
    pub fn open_file_in_editor(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.open_file_in_editor_at_line(resource, None, cx);
    }

    /// Opens `resource` as an Editor `File` tab at an optional 1-based line number (`F1`).
    pub fn open_file_in_editor_at_line(
        &mut self,
        resource: ResourceRef,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.push_toast("Open a project before opening a file.", true);
            cx.notify();
            return;
        };
        let pending_origin = self.prepare_editor_origin_from_chat(cx);
        let pending_line = line.filter(|&l| l > 0).map(|l| (resource.clone(), l));
        if self.open_file_tab_for_project_checked(project_id, resource, cx) {
            self.editor_pending_line = pending_line;
            if let Some(origin) = pending_origin {
                self.editor_origin = Some(origin);
                cx.notify();
            }
        }
    }

    /// Returns from Editor mode to the originating Agent chat, split slot, and scroll offset (`F1`).
    pub fn return_to_origin_chat_from_editor(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(origin) = self.editor_origin.take() else {
            return false;
        };
        if let Some(scroll_y) = origin.scroll_y {
            ChatScrollMemory::queue_restore(
                origin.chat_id.clone(),
                SavedChatScroll {
                    scroll_y,
                    following: origin.following,
                },
                cx,
            );
        }
        self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Agent, cx);
        let same_project = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == origin.project_id);
        if same_project {
            let in_split = self.split_chats.as_ref().is_some_and(|sp| {
                sp.primary_chat_id == origin.chat_id || sp.secondary_chat_id == origin.chat_id
            });
            if in_split {
                self.focus_visible_chat(origin.chat_id, cx);
            } else {
                self.select_chat(origin.chat_id, cx);
            }
        } else {
            self.select_chat_in_project(&origin.project_id, origin.chat_id, cx);
        }
        true
    }

    pub fn enter_editor_review_for_file(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        let pending_origin = self.prepare_editor_origin_from_chat(cx);
        let Some(project) = self.active_project.clone() else {
            self.push_toast("Open a project before opening a diff.", true);
            cx.notify();
            return;
        };
        let prev_tab = self.active_editor_tab_id.clone();
        self.open_diff_tab(resource.clone(), cx);
        if self.active_editor_tab_id == prev_tab && self.window_mode != WorkbenchWindowMode::Editor
        {
            return;
        }
        if let Some(origin) = pending_origin {
            self.editor_origin = Some(origin);
        }
        if let Some(chat_id) = self.active_chat_id.clone() {
            let mut edited = self.active_chat_edited_files(false);
            if edited.is_empty() {
                edited = self.flattened_repo_changes();
            }
            let mut files: Vec<EditorReviewFile> = edited
                .into_iter()
                .map(|c| EditorReviewFile::from(c.resource))
                .collect();
            if !files.iter().any(|f| f.resource == resource) {
                files.insert(0, EditorReviewFile::from(resource.clone()));
            }
            self.editor_review = reduce_editor_review(
                &self.editor_review,
                EditorReviewIntent::Enter(Box::new(EnterEditorReviewPayload {
                    project_id: project.id,
                    chat_id,
                    origin: Some(EditorReviewOrigin::Changes),
                    files,
                    active_resource: Some(resource),
                    popover_mode: Some(EditorChatPopoverMode::Floating),
                    ..Default::default()
                })),
            );
            cx.notify();
        }
    }

    pub fn prune_project_editor_state(&mut self, project_id: &str) {
        self.editor_tabs.retain(|tab| match &tab.kind {
            EditorTabKind::File { project_id: p, .. }
            | EditorTabKind::Diff { project_id: p, .. } => p != project_id,
            EditorTabKind::Settings => true,
        });
        if self
            .active_editor_tab_id
            .as_deref()
            .is_some_and(|aid| !self.editor_tabs.iter().any(|t| t.id == aid))
        {
            self.active_editor_tab_id = self.editor_tabs.first().map(|t| t.id.clone());
        }
        if self
            .editor_origin
            .as_ref()
            .is_some_and(|o| o.project_id == project_id)
        {
            self.editor_origin = None;
        }
        if self
            .editor_review
            .session
            .as_ref()
            .is_some_and(|s| s.project_id == project_id)
        {
            self.editor_review.session = None;
        }
    }

    pub fn clear_review_if_chat(&mut self, chat_id: &str) {
        if self
            .editor_review
            .session
            .as_ref()
            .is_some_and(|s| s.chat_id == chat_id)
        {
            self.editor_review.session = None;
        }
    }

    pub fn dispatch_review_intent(&mut self, intent: EditorReviewIntent, cx: &mut Context<Self>) {
        self.editor_review = reduce_editor_review(&self.editor_review, intent);
        cx.notify();
    }
}
