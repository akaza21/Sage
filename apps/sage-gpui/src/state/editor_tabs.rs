//! Bounded Editor tab strip (`File | Diff | Settings` only) and `EditorReviewState` bridge.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewFile, EditorReviewIntent, EditorReviewOrigin,
    EnterEditorReviewPayload, reduce_editor_review,
};

use super::{ActiveOverlay, EditorTab, EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};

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
        let id = format!(
            "file:{project_id}:{}:{}",
            resource.root_id, resource.relative_path
        );
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return;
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
        self.set_window_mode(WorkbenchWindowMode::Editor, cx);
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
        self.set_window_mode(WorkbenchWindowMode::Editor, cx);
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

    pub fn enter_editor_review_for_file(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        if let (Some(project), Some(chat_id)) = (&self.active_project, &self.active_chat_id) {
            let files: Vec<EditorReviewFile> = self
                .turn_changes
                .iter()
                .map(|c| EditorReviewFile::from(c.resource.clone()))
                .collect();
            self.editor_review = reduce_editor_review(
                &self.editor_review,
                EditorReviewIntent::Enter(Box::new(EnterEditorReviewPayload {
                    project_id: project.id.clone(),
                    chat_id: chat_id.clone(),
                    origin: Some(EditorReviewOrigin::Changes),
                    files,
                    active_resource: Some(resource.clone()),
                    popover_mode: Some(EditorChatPopoverMode::Floating),
                    ..Default::default()
                })),
            );
        }
        self.open_diff_tab(resource, cx);
    }

    pub fn dispatch_review_intent(&mut self, intent: EditorReviewIntent, cx: &mut Context<Self>) {
        self.editor_review = reduce_editor_review(&self.editor_review, intent);
        cx.notify();
    }
}
