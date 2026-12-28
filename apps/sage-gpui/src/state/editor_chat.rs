use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{EditorChatPopoverMode, EditorReviewIntent};

use super::composer::{file_mention, mention_path};
use super::{SurfacePage, WorkbenchState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorPart {
    Code,
    Panel,
}

pub(super) struct EditorChatPlace {
    mode: EditorChatPopoverMode,
    steps_aside: bool,
    covers_code: bool,
    part_asked: Option<EditorPart>,
}

impl EditorChatPlace {
    pub(super) const HIDDEN: Self = Self {
        mode: EditorChatPopoverMode::Closed,
        steps_aside: false,
        covers_code: false,
        part_asked: None,
    };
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
                (
                    &origin.project_id,
                    &origin.chat_id,
                    self.editor_chat_place.mode,
                )
            }
        };
        if &self.active_project.as_ref()?.id != project_id {
            return None;
        }
        let is_aside = self.editor_chat_place.steps_aside && mode == EditorChatPopoverMode::Docked;
        let mode = if self.visible_chat_ids().contains(chat_id) && !is_aside {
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

    pub(crate) fn shows_composer(&self) -> bool {
        match self.window_mode {
            WorkbenchWindowMode::Surface => self.surface_page == SurfacePage::Now,
            WorkbenchWindowMode::Agent => true,
            WorkbenchWindowMode::Editor => self.shows_editor_chat(),
        }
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
            self.sync_chats_with_level();
            self.request_composer_focus();
        } else {
            self.take_keyboard_from_chat();
        }
    }

    pub fn add_file_to_editor_chat(&mut self, file: &ResourceRef, cx: &mut Context<Self>) {
        let Some((chat_id, _)) = self.editor_chat() else {
            return;
        };
        let chat_id = chat_id.to_owned();
        let draft = self.composer_drafts.get(&chat_id);
        let mut draft = draft.cloned().unwrap_or_default();
        if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
            draft.push(' ');
        }
        let path = mention_path(self.active_project.as_ref(), file);
        draft.push_str(&file_mention(&path));
        self.set_composer_draft(&chat_id, draft, cx);
        let mode = match self.editor_chat_mode() {
            EditorChatPopoverMode::Floating => EditorChatPopoverMode::Floating,
            _ => EditorChatPopoverMode::Docked,
        };
        self.set_editor_chat_mode(mode, cx);
    }

    const fn take_keyboard_from_chat(&mut self) {
        if self.focused_composer_handle.is_some() {
            self.ask_editor_focus();
        }
    }

    fn place_editor_chat(&mut self, mode: EditorChatPopoverMode, cx: &mut Context<Self>) {
        self.editor_chat_place.mode = mode;
        self.editor_chat_place.steps_aside = false;
        self.dispatch_review_intent(
            EditorReviewIntent::SetPopoverMode { popover_mode: mode },
            cx,
        );
    }

    pub(crate) fn put_editor_chat_aside(
        &mut self,
        code_takes_keyboard: bool,
        cx: &mut Context<Self>,
    ) {
        self.editor_chat_place.steps_aside = true;
        if code_takes_keyboard {
            self.take_keyboard_from_chat();
        }
        cx.notify();
    }

    pub(crate) fn bring_editor_chat_back(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.editor_chat_place.steps_aside) {
            cx.notify();
        }
    }

    pub(crate) fn set_editor_chat_covers_code(&mut self, covers: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.editor_chat_place.covers_code, covers) != covers {
            cx.notify();
        }
    }

    pub(crate) const fn shows_editor_panel(&self) -> bool {
        self.terminal_open && !self.editor_chat_place.covers_code
    }

    pub(crate) fn asks_for_covered_panel(&self) -> bool {
        self.editor_chat_place.covers_code
            && self.editor_chat_place.part_asked == Some(EditorPart::Panel)
    }

    pub(crate) const fn take_editor_part_asked(&mut self) -> Option<EditorPart> {
        self.editor_chat_place.part_asked.take()
    }

    pub(crate) fn show_editor_code(&mut self) {
        self.editor_panel_fills_center = false;
        self.editor_chat_place.part_asked = Some(EditorPart::Code);
    }

    pub(crate) fn show_editor_panel(&mut self, cx: &mut Context<Self>) {
        self.terminal_open = true;
        self.editor_chat_place.part_asked = Some(EditorPart::Panel);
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
