use gpui::{App, FocusHandle, Focusable as _};
use gpui_component::Rope;

use super::EditorView;

pub(crate) struct ActiveCode {
    pub(crate) text: Rope,
    pub(crate) path: String,
    pub(crate) cursor: (usize, usize),
    pub(crate) focus: FocusHandle,
}

impl EditorView {
    pub(crate) fn active_code(&self, cx: &App) -> Option<ActiveCode> {
        let tab = self.state.read(cx).active_editor_tab_id.as_ref()?;
        let code = self.code_tabs.get(tab)?.0.read(cx);
        Some(ActiveCode {
            text: code.editor.read(cx).text().clone(),
            path: code.resource.relative_path.clone(),
            cursor: code.cursor_line_col(),
            focus: code.editor.focus_handle(cx),
        })
    }
}
