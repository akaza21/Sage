//! Bounded Editor tab strip (`File | Diff | Settings` only) and `EditorReviewState` bridge.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewFile, EditorReviewIntent, EditorReviewOrigin,
    EditorReviewScope, EnterEditorReviewPayload, reduce_editor_review,
};

use super::editor_resource_ops::editor_tab_id;
use super::{
    ChatScrollMemory, ChatTurnFilter, EditorOriginChat, EditorTab, EditorTabKind, MAX_EDITOR_TABS,
    SavedChatScroll, SurfacePage, WorkbenchState,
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
    ) -> bool {
        let (id, _) = editor_tab_id("file", &project_id, &resource);
        let title = self.disambiguated_tab_title(&resource, false);
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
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
        self.activate_resource_tab(id, cx);
        true
    }

    fn activate_resource_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.active_editor_tab_id = Some(id);
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.ensure_nav_history_seeded();
            self.record_current_nav_entry();
            cx.notify();
        } else {
            self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Editor, cx);
        }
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
    ) -> bool {
        let (id, _) = editor_tab_id("diff", &project_id, &resource);
        let title = self.disambiguated_tab_title(&resource, true);
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
            self.editor_tabs.push(EditorTab {
                id: id.clone(),
                title,
                kind: EditorTabKind::Diff {
                    project_id,
                    resource,
                },
            });
        }
        self.activate_resource_tab(id, cx);
        true
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.open_editor_settings_tab(cx);
        } else {
            self.open_settings_page(cx);
        }
    }

    pub fn settings_page_open(&self) -> bool {
        self.window_mode == WorkbenchWindowMode::Surface
            && self.surface_page == SurfacePage::Settings
    }

    pub(super) fn open_settings_page(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        self.open_surface_page(SurfacePage::Settings, cx);
    }

    pub(super) fn open_editor_settings_tab(&mut self, cx: &mut Context<Self>) {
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
        if self.open_file_tab_for_project(project_id, resource, cx) {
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
        self.enter_editor_review_for_file_in_chat(None, None, resource, cx);
    }

    /// Opens a per-file Diff tab in Editor mode scoped to `(chat_id, turn_id, resource)`,
    /// focusing `chat_id` first when invoked from an unfocused pane in 2-chat split mode.
    pub fn enter_editor_review_for_file_in_chat(
        &mut self,
        chat_id: Option<String>,
        turn_id: Option<String>,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        if let Some(cid) = chat_id.as_deref()
            && self.active_chat_id.as_deref() != Some(cid)
        {
            if self.visible_chat_ids().iter().any(|id| id == cid) {
                self.focus_visible_chat(cid.to_owned(), cx);
            } else {
                self.select_chat(cid.to_owned(), cx);
            }
        }
        let pending_origin = self.prepare_editor_origin_from_chat(cx);
        let Some(project) = self.active_project.clone() else {
            self.push_toast("Open a project before opening a diff.", true);
            cx.notify();
            return;
        };
        if !self.open_diff_tab_for_project(project.id.clone(), resource.clone(), cx) {
            return;
        }
        if let Some(origin) = pending_origin {
            self.editor_origin = Some(origin);
        }
        let target_chat_id = chat_id.or_else(|| self.active_chat_id.clone());
        if let Some(cid) = target_chat_id {
            let (latest_editing_turn_id, _) =
                self.chat_edited_files_for(&cid, ChatTurnFilter::LatestEditingTurn);
            let turn_pinned = turn_id
                .as_deref()
                .is_some_and(|tid| latest_editing_turn_id.as_deref() != Some(tid));
            let turn_filter = turn_id
                .as_deref()
                .map_or(ChatTurnFilter::LatestEditingTurn, ChatTurnFilter::TurnId);
            let (resolved_turn_id, turn_changes) = self.chat_edited_files_for(&cid, turn_filter);
            let (_, chat_changes) = self.chat_edited_files_for(&cid, ChatTurnFilter::AllTurns);
            let turn_files: Vec<EditorReviewFile> = turn_changes
                .into_iter()
                .map(|c| EditorReviewFile::from(c.resource))
                .collect();
            let chat_files: Vec<EditorReviewFile> = chat_changes
                .into_iter()
                .map(|c| EditorReviewFile::from(c.resource))
                .collect();
            let initial_scope = if turn_files.iter().any(|f| f.resource == resource) {
                EditorReviewScope::ThisTurn
            } else if chat_files.iter().any(|f| f.resource == resource) {
                EditorReviewScope::ThisChat
            } else {
                EditorReviewScope::AllGit
            };
            self.editor_review = reduce_editor_review(
                &self.editor_review,
                EditorReviewIntent::Enter(Box::new(EnterEditorReviewPayload {
                    project_id: project.id,
                    chat_id: cid,
                    turn_id: resolved_turn_id,
                    turn_pinned,
                    scope: Some(initial_scope),
                    origin: Some(EditorReviewOrigin::Changes),
                    turn_files: Some(turn_files),
                    chat_files: Some(chat_files),
                    active_resource: Some(resource),
                    popover_mode: Some(EditorChatPopoverMode::Floating),
                    ..Default::default()
                })),
            );
            cx.notify();
        }
    }

    pub fn prune_project_editor_state(&mut self, project_id: &str) {
        self.editor_tabs.retain(|tab| {
            tab.kind
                .project_resource()
                .is_none_or(|(p, _)| p != project_id)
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
        if self
            .right_pane_diff_turn_id
            .as_ref()
            .is_some_and(|(cid, _)| cid == chat_id)
        {
            self.right_pane_diff_turn_id = None;
        }
    }

    pub fn dispatch_review_intent(&mut self, intent: EditorReviewIntent, cx: &mut Context<Self>) {
        self.editor_review = reduce_editor_review(&self.editor_review, intent);
        cx.notify();
    }
}
