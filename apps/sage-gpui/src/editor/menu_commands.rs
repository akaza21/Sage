use gpui::{App, Context, Entity, FocusHandle, Focusable as _};

use super::EditorView;
use super::code_tab::CodeTabView;
use crate::state::EditorRailTab;

impl EditorView {
    fn active_code(&self, cx: &App) -> Option<&Entity<CodeTabView>> {
        let id = self.state.read(cx).active_editor_tab_id.as_ref()?;
        self.code_tabs.get(id).map(|(view, _)| view)
    }

    pub(crate) fn code_focus(&self, cx: &App) -> Option<FocusHandle> {
        let code = self.active_code(cx)?.read(cx);
        Some(code.editor.read(cx).focus_handle(cx))
    }

    pub(crate) fn has_unsaved_code(&self, cx: &App) -> bool {
        self.active_code(cx).is_some_and(|code| {
            let code = code.read(cx);
            code.dirty && !code.saving
        })
    }

    pub(crate) fn revert_active_file(&self, cx: &mut Context<Self>) {
        if let Some(code) = self.active_code(cx).cloned() {
            code.update(cx, |code, cx| code.request_revert(cx));
        }
    }

    pub(crate) fn start_new_file(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Explorer, cx);
        });
        self.rail
            .update(cx, |rail, cx| rail.explorer.start_new_file(&rail.state, cx));
    }
}
