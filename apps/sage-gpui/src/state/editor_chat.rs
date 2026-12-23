use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::{EditorChatPopoverMode, EditorReviewIntent};

use super::WorkbenchState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorPart {
    Code,
    Panel,
}

impl WorkbenchState {
    pub fn editor_chat(&self) -> Option<(&str, EditorChatPopoverMode)> {
        let (project_id, chat_id, mode) = match (&self.editor_review.session, &self.editor_origin) {
            (Some(review), origin)
                if origin
                    .as_ref()
                    .is_none_or(|origin| origin.chat_id == review.chat_id) =>
            {
                (&review.project_id, &review.chat_id, review.popover_mode)
            }
            (_, origin) => {
                let origin = origin.as_ref()?;
                (&origin.project_id, &origin.chat_id, self.editor_chat_mode)
            }
        };
        if &self.active_project.as_ref()?.id != project_id {
            return None;
        }
        let is_loaded = self.visible_chat_ids().contains(chat_id);
        let mode = if is_loaded {
            mode
        } else {
            EditorChatPopoverMode::Closed
        };
        Some((chat_id, mode))
    }

    pub(crate) fn editor_chat_mode(&self) -> EditorChatPopoverMode {
        self.editor_chat()
            .map_or(EditorChatPopoverMode::Closed, |(_, mode)| mode)
    }

    pub(crate) fn shows_editor_chat(&self) -> bool {
        self.window_mode == WorkbenchWindowMode::Editor
            && matches!(
                self.editor_chat_mode(),
                EditorChatPopoverMode::Docked | EditorChatPopoverMode::Floating
            )
    }

    pub fn set_editor_chat_mode(&mut self, mode: EditorChatPopoverMode, cx: &mut Context<Self>) {
        let Some((chat_id, _)) = self.editor_chat() else {
            self.push_toast("Open a file from a chat to see that chat here.", false);
            cx.notify();
            return;
        };
        let chat_id = chat_id.to_owned();
        if mode != EditorChatPopoverMode::Closed && !self.visible_chat_ids().contains(&chat_id) {
            self.select_chat(chat_id, cx);
        }
        self.place_editor_chat(mode, cx);
        if self.shows_editor_chat() {
            self.request_composer_focus();
        } else if self.focused_composer_handle.is_some() {
            self.ask_editor_focus();
        }
    }

    pub(crate) fn place_editor_chat(
        &mut self,
        mode: EditorChatPopoverMode,
        cx: &mut Context<Self>,
    ) {
        self.editor_chat_mode = mode;
        self.dispatch_review_intent(
            EditorReviewIntent::SetPopoverMode { popover_mode: mode },
            cx,
        );
    }

    pub(crate) fn dock_editor_chat_again(&mut self, cx: &mut Context<Self>) {
        if self.editor_chat_mode() == EditorChatPopoverMode::Closed {
            self.place_editor_chat(EditorChatPopoverMode::Docked, cx);
        }
    }

    pub(crate) fn show_editor_code(&mut self) {
        self.editor_panel_fills_center = false;
        self.editor_part_asked = Some(EditorPart::Code);
    }

    pub(crate) fn show_editor_panel(&mut self, cx: &mut Context<Self>) {
        self.terminal_open = true;
        self.editor_part_asked = Some(EditorPart::Panel);
        cx.notify();
    }

    pub fn toggle_right_side(&mut self, cx: &mut Context<Self>) {
        match self.window_mode {
            WorkbenchWindowMode::Surface => {}
            WorkbenchWindowMode::Agent => self.set_right_pane(!self.right_pane_open, false, cx),
            WorkbenchWindowMode::Editor => {
                let mode = match self.editor_chat_mode() {
                    EditorChatPopoverMode::Docked => EditorChatPopoverMode::Closed,
                    _ => EditorChatPopoverMode::Docked,
                };
                self.set_editor_chat_mode(mode, cx);
            }
        }
    }

    pub(crate) fn open_editor_chat_in_agent(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, _)) = self.editor_chat() else {
            return;
        };
        let chat_id = chat_id.to_owned();
        let came_from_it = |origin: &super::EditorOriginChat| origin.chat_id == chat_id;
        if self.editor_origin.as_ref().is_some_and(came_from_it) {
            self.return_to_origin_chat_from_editor(cx);
        } else if let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.open_chat_in_agent(&project_id, chat_id, cx);
        }
    }
}
