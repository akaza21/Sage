use gpui::{Action, App, Context};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::EditorChatPopoverMode;

use crate::shell::{ToggleRightPane, ToggleSidebar, ToggleTerminal, keys_of};
use sage_gpui_core::state::WorkbenchState;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::shell::notch) enum LayoutPart {
    SideBar,
    Panel,
    Chat,
    Option(&'static str),
    SideBarOnRight(bool),
}

pub(super) const SHOWN: [(&str, LayoutPart); 6] = [
    ("Primary Side Bar", LayoutPart::SideBar),
    ("Panel", LayoutPart::Panel),
    ("Chat", LayoutPart::Chat),
    (
        "Activity Bar: Compact",
        LayoutPart::Option("workbench.activityBar.compact"),
    ),
    ("Breadcrumbs", LayoutPart::Option("breadcrumbs.enabled")),
    ("Status Bar", LayoutPart::Option("editor.statusBar")),
];
pub(super) const PLACED: [(&str, LayoutPart); 2] = [
    ("Side Bar on the Left", LayoutPart::SideBarOnRight(false)),
    ("Side Bar on the Right", LayoutPart::SideBarOnRight(true)),
];

impl LayoutPart {
    pub(super) fn is_on(self, state: &WorkbenchState) -> bool {
        match self {
            Self::SideBar => state.sidebar_open(),
            Self::Panel => state.shows_editor_panel(),
            Self::Chat => state.shows_editor_chat(),
            Self::Option(key) => state.is_editor_option_on(key),
            Self::SideBarOnRight(right) => state.is_editor_side_bar_right() == right,
        }
    }

    pub(super) const fn icon(self, is_on: bool) -> AssetIcon {
        match (self, is_on) {
            (Self::SideBarOnRight(_), true) => AssetIcon::Check,
            (Self::SideBarOnRight(_), false) => AssetIcon::Circle,
            (_, true) => AssetIcon::Eye,
            (_, false) => AssetIcon::EyeOff,
        }
    }

    pub(super) fn change(self, state: &mut WorkbenchState, cx: &mut Context<WorkbenchState>) {
        match self {
            Self::SideBar => state.toggle_sidebar(cx),
            Self::Panel => state.toggle_terminal(cx),
            Self::Chat if self.is_on(state) => {
                state.set_editor_chat_mode(EditorChatPopoverMode::Closed, cx);
            }
            Self::Chat => state.set_editor_chat_mode(EditorChatPopoverMode::Docked, cx),
            Self::Option(key) => state.toggle_editor_option(key, cx),
            Self::SideBarOnRight(_) if self.is_on(state) => {}
            Self::SideBarOnRight(_) => state.move_editor_side_bar(cx),
        }
    }

    pub(super) fn keys(self, cx: &App) -> String {
        let action: &dyn Action = match self {
            Self::SideBar => &ToggleSidebar,
            Self::Panel => &ToggleTerminal,
            Self::Chat => &ToggleRightPane,
            _ => return String::new(),
        };
        keys_of(action, cx)
    }
}
