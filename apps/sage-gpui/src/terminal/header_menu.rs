use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::popover::{
    PopoverDismissRegistry, PopoverPlacement, anchor_from_button_bounds, clamp_popover_rect,
    render_anchored_popover,
};
use crate::settings::TERMINAL_SHELLS;
use crate::state::SettingsSection;
use crate::theme::SagePalette;
use crate::ui::{MenuRow, context_menu_separator, context_menu_surface, step_menu_focus};

use super::TerminalDock;

const SHELL_MENU_WIDTH: f32 = 200.0;
const SHELL_MENU_ROW_HEIGHT: f32 = 26.0;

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
        if opens {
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
    window: &Window,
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
    let focusable = |row: MenuRow| {
        row.build_compact(&palette)
            .tab_index(0)
            .focus_visible(move |row| row.bg(palette.row_pressed))
    };
    let rows = shells.iter().map(|&(shell, label)| {
        let label = if shell == "auto" {
            "Default Shell"
        } else {
            label
        };
        focusable(MenuRow::new(format!("term-shell-{shell}"), label))
            .debug_selector(move || format!("term-shell-{shell}"))
            .on_click(cx.listener(move |dock, _, window, cx| {
                dock.close_header_menu(cx);
                dock.spawn_shell(Some(shell.to_owned()), None, None, true, cx);
                window.focus(&dock.focus_handle, cx);
            }))
    });
    let card = context_menu_surface(&palette)
        .w(px(SHELL_MENU_WIDTH))
        .children(rows.collect::<Vec<_>>())
        .child(context_menu_separator(&palette))
        .child(
            focusable(MenuRow::new("term-shell-settings", "Terminal Settings")).on_click(
                cx.listener(|dock, _, _, cx| {
                    dock.close_header_menu(cx);
                    dock.state.update(cx, |state, cx| {
                        state.open_settings_section(SettingsSection::Editor, cx);
                    });
                }),
            ),
        );
    let viewport = window.viewport_size();
    let origin = dock.viewport_geom.get().origin;
    let placed = clamp_popover_rect(PopoverPlacement {
        anchor: anchor_from_button_bounds(&dock.shell_menu_button, origin),
        width: SHELL_MENU_WIDTH,
        height: SHELL_MENU_ROW_HEIGHT * (shells.len() + 2) as f32,
        viewport_w: f32::from(viewport.width),
        viewport_h: f32::from(viewport.height),
        container_origin: (0.0, 0.0),
        min_left: 8.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 2.0,
        gap_below: 2.0,
    });
    let anchor = div()
        .absolute()
        .left(px(placed.left) - origin.x)
        .top(px(placed.top) - origin.y);
    let this = cx.weak_entity();
    Some(render_anchored_popover(
        HeaderMenu::Shells.id(),
        anchor,
        dock.with_menu_keys(card),
        move |cx| {
            this.update(cx, TerminalDock::close_header_menu)
                .unwrap_or(false)
        },
        cx,
    ))
}
