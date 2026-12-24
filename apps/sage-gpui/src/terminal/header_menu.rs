use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, SharedString, Window,
};

use crate::popover::{PopoverDismissRegistry, anchor_from_button_bounds};
use crate::settings::TERMINAL_SHELLS;
use crate::state::SettingsSection;
use crate::theme::SagePalette;
use crate::ui::{ContextMenu, ContextMenuItem, step_menu_focus};

use super::TerminalDock;

const SHELL_MENU_WIDTH: f32 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeaderMenu {
    OtherProjects,
    Shells,
}

impl HeaderMenu {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::OtherProjects => "term-other-projects",
            Self::Shells => "term-shell-menu",
        }
    }
}

impl TerminalDock {
    pub(super) fn toggle_header_menu(
        &mut self,
        menu: HeaderMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_open = self.header_menu == Some(menu);
        let opens = PopoverDismissRegistry::should_open_on_toggle(menu.id(), is_open, window, cx);
        self.header_menu = opens.then_some(menu);
        if opens && menu == HeaderMenu::OtherProjects {
            window.focus(&self.menu_focus, cx);
        }
        cx.notify();
    }

    pub(super) fn close_header_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.header_menu.take().is_some();
        if was_open {
            cx.notify();
        }
        was_open
    }

    pub(super) fn return_focus_from_closed_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.header_menu.is_none() && self.menu_focus.contains_focused(window, cx) {
            cx.defer_in(window, |dock, window, cx| {
                if dock.header_menu.is_none() {
                    window.focus(&dock.focus_handle, cx);
                }
            });
        }
    }

    pub(super) fn with_menu_keys(&self, card: Div) -> AnyElement {
        let menu = self.menu_focus.clone();
        card.track_focus(&self.menu_focus)
            .on_key_down(move |event, window, cx| {
                step_menu_focus(&menu, event, window, cx);
                if event.keystroke.key != "escape" {
                    cx.stop_propagation();
                }
            })
            .into_any_element()
    }
}

pub(super) fn render_shell_menu(
    dock: &TerminalDock,
    palette: SagePalette,
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> Option<AnyElement> {
    if dock.header_menu != Some(HeaderMenu::Shells) {
        return None;
    }
    let shells = if cfg!(windows) {
        TERMINAL_SHELLS
    } else {
        &TERMINAL_SHELLS[..1]
    };
    let shells = shells.iter().map(|&(shell, label)| {
        let label = if shell == "auto" {
            "Default Shell"
        } else {
            label
        };
        dock_item(
            format!("term-shell-{shell}"),
            label,
            cx,
            move |dock, window, cx| {
                dock.spawn_shell(Some(shell.to_owned()), None, None, true, cx);
                window.focus(&dock.focus_handle, cx);
            },
        )
    });
    let settings = dock_item(
        "term-shell-settings",
        "Terminal Settings",
        cx,
        |dock, _, cx| {
            dock.state.update(cx, |state, cx| {
                state.open_settings_section(SettingsSection::Editor, cx);
            });
        },
    );
    let groups = vec![shells.collect(), vec![settings]];
    let at = anchor_from_button_bounds(&dock.shell_menu_button, window.mouse_position());
    let menu = ContextMenu::new(HeaderMenu::Shells.id(), at, groups).width(SHELL_MENU_WIDTH);
    let this = cx.weak_entity();
    let close = move |cx: &mut App| {
        let _ = this.update(cx, TerminalDock::close_header_menu);
    };
    Some(menu.render(palette, window, close, cx))
}

pub(super) fn dock_item(
    id: impl Into<SharedString>,
    label: &'static str,
    cx: &Context<TerminalDock>,
    run: impl Fn(&mut TerminalDock, &mut Window, &mut Context<TerminalDock>) + 'static,
) -> ContextMenuItem {
    let dock = cx.weak_entity();
    ContextMenuItem::new(id, label, move |window, cx| {
        let _ = dock.update(cx, |dock, cx| run(dock, window, cx));
    })
}
