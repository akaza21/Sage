//! Slot abstractions decoupling `EditorView` from `ChatPane` and `sage-gpui-diagrams`.

use std::rc::Rc;

use gpui::{AnyElement, App, Entity, Window};

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;

pub type EditorChatRender = Rc<dyn Fn(&Window, &App) -> AnyElement>;
pub type EditorChatHasKeyboard = Rc<dyn Fn(&Window, &App) -> bool>;

/// Spec passed from Layer 7 `sage-gpui-editor` to Layer 9 `sage-gpui-shell` for optional
/// Mermaid / SVG diagram rendering inside Markdown Preview without violating crate layering.
pub struct EditorDiagramSpec {
    pub id: String,
    pub source: String,
    pub is_svg: bool,
    pub title: String,
}

pub type EditorDiagramRender =
    Rc<dyn Fn(EditorDiagramSpec, Entity<WorkbenchState>, &SagePalette) -> AnyElement>;

#[derive(Clone)]
pub struct EditorChatSlot {
    pub render: EditorChatRender,
    pub has_keyboard: EditorChatHasKeyboard,
}

#[derive(Clone, Default)]
pub struct EditorViewSlots {
    pub chat: Option<EditorChatSlot>,
    pub render_diagram: Option<EditorDiagramRender>,
}
