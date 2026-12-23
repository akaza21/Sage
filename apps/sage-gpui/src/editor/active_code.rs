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
        let view = self.active_code_view(cx)?;
        let code = view.read(cx);
        Some(ActiveCode {
            text: code.editor.read(cx).text().clone(),
            path: code.document.read(cx).resource.relative_path.clone(),
            cursor: code.cursor_line_col(),
            focus: code.editor.focus_handle(cx),
        })
    }
}
