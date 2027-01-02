//! Slot abstractions decoupling `EditorView` from `ChatPane` and `EditorOptions`.

use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, IntoElement, Render, Window, div,
};

use sage_gpui_core::state::WorkbenchState;

pub type EditorChatRender = Rc<dyn Fn(&Window, &App) -> AnyElement>;
pub type EditorChatHasKeyboard = Rc<dyn Fn(&Window, &App) -> bool>;
pub type EditorOptionsFocusSearch = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct EditorChatSlot {
    pub render: EditorChatRender,
    pub has_keyboard: EditorChatHasKeyboard,
}

#[derive(Clone)]
pub struct EditorOptionsSlot {
    pub view: AnyView,
    pub focus_search: EditorOptionsFocusSearch,
}

pub type EditorOptionsFactory =
    Rc<dyn Fn(Entity<WorkbenchState>, &mut Window, &mut App) -> EditorOptionsSlot>;

#[derive(Clone)]
pub struct EditorViewSlots {
    pub chat: Option<EditorChatSlot>,
    pub make_options: EditorOptionsFactory,
}

struct EmptyOptionsView;

impl Render for EmptyOptionsView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Default for EditorViewSlots {
    fn default() -> Self {
        Self {
            chat: None,
            make_options: Rc::new(|_, _, cx| EditorOptionsSlot {
                view: cx.new(|_| EmptyOptionsView).into(),
                focus_search: Rc::new(|_, _| {}),
            }),
        }
    }
}
