//! Bounded Editor tab strip (`File | Diff | Welcome | Review`) and `EditorReviewState` bridge.

mod mru;
mod pages;

use gpui::Context;
use lsp_types::Position;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewFile, EditorReviewIntent, EditorReviewOrigin,
    EditorReviewScope, EnterEditorReviewPayload, reduce_editor_review,
};
use sage_workbench_store::EditorPlace;

use super::editor_resource_ops::editor_tab_id;
use super::{
    ChatScrollMemory, ChatTurnFilter, EditorOriginChat, EditorTab, EditorTabKind, MAX_EDITOR_TABS,
    SavedChatScroll, SettingsSection, SurfacePage, WorkbenchState,
};

impl WorkbenchState {
    /// Closes the oldest File or Diff tab without unsaved text. Unsaved tabs always stay.
    pub(super) fn evict_editor_tab(&mut self, keep_active: bool) -> bool {
        let active = self.active_editor_tab_id.as_deref().filter(|_| keep_active);
        let oldest = self.editor_tabs.iter().position(|tab| {
            Some(tab.id.as_str()) != active
                && match &tab.kind {
                    EditorTabKind::File { dirty, .. } => !dirty,
                    EditorTabKind::Diff { .. } | EditorTabKind::Welcome => true,
                    EditorTabKind::Review { .. } => false,
                }
        });
        oldest.map(|index| self.editor_tabs.remove(index)).is_some()
    }

    pub(super) fn ensure_editor_tab_slot(&mut self) -> bool {
        if self.editor_tabs.len() < MAX_EDITOR_TABS
            || self.evict_editor_tab(true)
            || self.evict_editor_tab(false)
        {
            return true;
        }
        self.push_toast(
            "All open tabs have unsaved edits. Save or close a tab first.",
            true,
        );
        false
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
        if !self.ensure_project_active(&project_id, cx) {
            return false;
        }
        let (id, _) = editor_tab_id("file", &project_id, &resource);
        let title = self.disambiguated_tab_title(&resource, false);
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
            let dirty = self.has_dirty_editor_tab(&project_id, &resource);
            self.editor_tabs.push(EditorTab {
                id: id.clone(),
                title,
                kind: EditorTabKind::File {
                    project_id,
                    resource,
                    dirty,
                },
                place: EditorPlace::default(),
            });
        } else {
            self.editor_folders.opened_again = Some(id.clone());
        }
        self.activate_resource_tab(id, cx);
        true
    }

    pub(super) fn activate_resource_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.active_editor_tab_id = Some(id);
        self.sync_mru_for(cx.entity_id(), true, cx);
        self.save_editor_tabs_soon(cx);
        self.show_editor_code();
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
        self.open_changes_tab(project_id, resource, None, cx)
    }

    /// Shows a file of the open review in the one Review tab.
    pub fn review_file(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        let Some(session) = self.editor_review.session.as_mut() else {
            return;
        };
        session.active_resource = Some(resource.clone());
        let project_id = session.project_id.clone();
        self.show_in_review_tab(project_id, resource, cx);
    }

    fn show_in_review_tab(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ensure_project_active(&project_id, cx) {
            return false;
        }
        self.use_side_of_tab(EditorTab::REVIEW_ID);
        let review = EditorTab::review(project_id, resource);
        if let Some(tab) = self
            .editor_tabs
            .iter_mut()
            .find(|tab| tab.id == EditorTab::REVIEW_ID)
        {
            *tab = review;
        } else {
            self.remove_editor_tab(EditorTab::REVIEW_ID);
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
            self.editor_tabs.push(review);
        }
        self.activate_resource_tab(EditorTab::REVIEW_ID.into(), cx);
        true
    }

    pub fn finish_review(&mut self, cx: &mut Context<Self>) {
        self.use_side_of_tab(EditorTab::REVIEW_ID);
        self.close_tab_on_active_side(EditorTab::REVIEW_ID, cx);
        self.dispatch_review_intent(EditorReviewIntent::Clear, cx);
    }

    /// Prepares the originating Agent chat and scroll anchor before transitioning to Editor mode.
    pub(super) fn prepare_editor_origin_from_chat(
        &self,
        cx: &gpui::App,
    ) -> Option<EditorOriginChat> {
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
            chat_title: self.shown_chat_title(chat_id),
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
        let pending_line = line
            .and_then(|line| line.checked_sub(1))
            .map(|row| (resource.clone(), Some(Position::new(row as u32, 0))));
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

    pub fn open_chat_in_editor(&mut self, chat_id: Option<&str>, cx: &mut Context<Self>) {
        let edited = chat_id.map(|id| {
            let (_, files) = self.chat_edited_files_for(id, ChatTurnFilter::LatestEditingTurn);
            files.into_iter().next()
        });
        match edited.flatten() {
            Some(file) => self.enter_editor_review_for_file_in_chat(
                chat_id.map(str::to_owned),
                None,
                file.resource,
                cx,
            ),
            None => self.set_window_mode(WorkbenchWindowMode::Editor, cx),
        }
    }

    /// Opens the Review tab in Editor mode scoped to `(chat_id, turn_id, resource)`,
    /// focusing `chat_id` first when invoked from an unfocused pane in 2-chat split mode.
    pub fn enter_editor_review_for_file_in_chat(
        &mut self,
        chat_id: Option<String>,
        turn_id: Option<String>,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        self.enter_editor_review_for_file_in_chat_with_width(chat_id, turn_id, resource, None, cx);
    }

    pub fn enter_editor_review_for_file_in_chat_with_width(
        &mut self,
        chat_id: Option<String>,
        turn_id: Option<String>,
        resource: ResourceRef,
        window_width: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        if let Some(width) = window_width {
            self.set_editor_viewport_width(width);
        }
        if let Some(cid) = chat_id.as_deref()
            && self.active_chat_id.as_deref() != Some(cid)
        {
            if self.visible_chat_ids().iter().any(|id| id == cid) {
                self.focus_visible_chat(cid.to_owned(), cx);
            } else {
                self.select_chat(cid.to_owned(), cx);
            }
        }
        let entering_from_outside = self.window_mode != WorkbenchWindowMode::Editor;
        let pending_origin = self.prepare_editor_origin_from_chat(cx);
        let default_mode = self.default_companion_chat_mode();
        let shown_as = if entering_from_outside {
            default_mode
        } else {
            Some(self.editor_chat_mode())
                .filter(|mode| *mode != EditorChatPopoverMode::Closed)
                .unwrap_or(default_mode)
        };
        let Some(project) = self.active_project.clone() else {
            self.push_toast("Open a project before opening a diff.", true);
            cx.notify();
            return;
        };
        let target_chat_id = chat_id.or_else(|| self.active_chat_id.clone());
        let is_open = if target_chat_id.is_some() {
            self.show_in_review_tab(project.id.clone(), resource.clone(), cx)
        } else {
            self.open_diff_tab_for_project(project.id.clone(), resource.clone(), cx)
        };
        if !is_open {
            return;
        }
        if let Some(origin) = pending_origin {
            self.editor_origin = Some(origin);
        }
        self.set_editor_chat_place_mode(shown_as);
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
                    popover_mode: Some(shown_as),
                    ..Default::default()
                })),
            );
            cx.notify();
        }
    }

    pub fn prune_project_editor_state(&mut self, project_id: &str) {
        self.forget_folder_tabs(project_id);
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
            self.remove_editor_tab(EditorTab::REVIEW_ID);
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
        self.end_review_out_of_sight();
        cx.notify();
    }
}
