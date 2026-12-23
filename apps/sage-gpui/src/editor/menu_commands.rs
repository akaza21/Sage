use gpui::{App, Context, FocusHandle, Focusable as _, Window};

use super::EditorView;
use crate::state::EditorRailTab;

impl EditorView {
    pub(crate) fn code_focus(&self, cx: &App) -> Option<FocusHandle> {
        let code = self.active_code_view(cx)?;
        Some(code.read(cx).editor.read(cx).focus_handle(cx))
    }

    pub(crate) fn chat_composer_focus(&self, cx: &App) -> FocusHandle {
        self.review_popover.read(cx).composer_focus(cx)
    }

    pub(crate) fn has_unsaved_code(&self, cx: &App) -> bool {
        self.active_code_view(cx)
            .is_some_and(|code| code.read(cx).document.read(cx).can_save())
    }

    pub(crate) fn save_shown_file(&self, cx: &mut Context<Self>) {
        if let Some(code) = self.active_code_view(cx) {
            let document = code.read(cx).document.clone();
            document.update(cx, |document, cx| document.save_now(cx));
        }
    }

    pub(crate) fn revert_active_file(&self, cx: &mut Context<Self>) {
        if let Some(code) = self.active_code_view(cx) {
            self.show_center(cx);
            let document = code.read(cx).document.clone();
            document.update(cx, |document, cx| document.ask_to_revert(true, cx));
        }
    }

    pub(crate) fn search_in_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Search, cx);
        });
        self.rail
            .update(cx, |rail, cx| rail.search.focus_input(window, cx));
    }

    pub(crate) fn start_new_file(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Explorer, cx);
        });
        self.rail
            .update(cx, |rail, cx| rail.explorer.start_new_file(&rail.state, cx));
    }
}
