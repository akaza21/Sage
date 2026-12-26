//! Clean header bar for the Editor-mode bottom terminal dock (`T4`).
//!
//! Holds the Output and Terminal tabs, and for terminals the name, New, the choice of shell, and
//! Kill. The list of two or more terminals is in `tab_list.rs`; Copy, Paste, Select all and Clear
//! are in the right-click menu (`menu.rs`).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

impl TerminalDock {
    /// Visible terminal tabs for the active project: `(tab_id, display_label, is_active, ended)`.
    pub(crate) fn visible_tab_headers(&self) -> Vec<(usize, String, bool, bool)> {
        let host_id = self.active_host_id();
        let project_key = self.active_project_key();
        let active_id = self.registry.active_tab_id_for_host(host_id, &project_key);
        self.registry
            .visible_tab_ids_for_host(host_id, &project_key)
            .into_iter()
            .map(|(tab_id, is_pending)| {
                let (label, ended) = if is_pending {
                    ("Starting…".to_owned(), false)
                } else {
                    self.sessions
                        .get(&tab_id)
                        .map(|t| (t.display_label().to_owned(), t.ended))
                        .unwrap_or_else(|| ("Terminal".to_owned(), false))
                };
                (tab_id, label, active_id == Some(tab_id), ended)
            })
            .collect()
    }

    pub(crate) fn start_rename_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .sessions
            .get(&tab_id)
            .map(|t| t.display_label().to_owned())
            .unwrap_or_default();
        self.renaming_tab = Some(tab_id);
        self.pending_rename_focus = true;
        self.pending_focus = false;
        self.rename_input
            .update(cx, |input, cx| input.set_value(current, window, cx));
        cx.notify();
    }

    pub(crate) fn commit_rename_tab(
        &mut self,
        refocus_terminal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.renaming_tab.take() else {
            return;
        };
        let next: String = self
            .rename_input
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(120)
            .collect();
        if let Some(tab) = self.sessions.get_mut(&tab_id) {
            tab.custom_title = (!next.is_empty()).then_some(next);
        }
        if refocus_terminal {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming_tab.take().is_some() {
            self.pending_rename_focus = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }
}

use crate::popover::bounds_tracker;
use crate::shell::{ToggleTerminal, with_keys};
use crate::terminal::TerminalCommand;
use crate::theme::SagePalette;

use super::TerminalDock;
use super::header_menu::HeaderMenu;
use super::output::{render_output_actions, render_panel_tabs};
use super::registry::TerminalCapacityError;
use crate::ui::panel_icon_button;

pub(super) const HEADER_HEIGHT: f32 = 32.0;

pub(super) fn render_header(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let state = dock.state.clone();
    let size_state = dock.state.clone();
    let focus = dock.panel_focus_handle(cx);
    let output = dock.output_on_top();
    let fills_center = dock.state.read(cx).editor_panel_fills_center;

    h_flex()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(8.0))
        .child(render_panel_tabs(output, palette, cx))
        .child(if output {
            render_output_actions(palette).into_any_element()
        } else {
            render_terminal_actions(dock, palette, cx).into_any_element()
        })
        .child(
            panel_icon_button(
                "term-fill-center",
                if fills_center {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronUp
                },
                if fills_center {
                    "Restore panel size"
                } else {
                    "Fill the center"
                },
            )
            .debug_selector(|| "term-fill-center".to_owned())
            .on_click(move |_, window, cx| {
                window.focus(&focus, cx);
                size_state.update(cx, |s, cx| {
                    s.editor_panel_fills_center = !s.editor_panel_fills_center;
                    cx.notify();
                });
            }),
        )
        .child(
            panel_icon_button(
                "term-close-dock",
                IconName::Close,
                with_keys("Hide Panel", &ToggleTerminal, cx),
            )
            .debug_selector(|| "term-close-dock".to_owned())
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.terminal_open = false;
                    cx.notify();
                });
            }),
        )
}

fn render_terminal_actions(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let host_id = dock.active_host_id();
    let active_project = dock.active_project_key();
    let capacity = dock.registry.can_spawn_for_host(host_id, &active_project);
    let other_count = dock
        .registry
        .other_project_tabs_for_host(host_id, &active_project)
        .len();
    let global_full = matches!(capacity, Err(TerminalCapacityError::GlobalLimit));
    let new_label = match capacity {
        Ok(()) => with_keys("New Terminal", &TerminalCommand::New, cx),
        Err(cap) => cap.message().into(),
    };
    let others_open = dock.header_menu == Some(HeaderMenu::OtherProjects);

    h_flex()
        .flex_1()
        .min_w_0()
        .justify_end()
        .gap(px(4.0))
        .children(dock.render_only_name(palette, cx))
        .when(other_count > 0, |row| {
            row.child(
                h_flex()
                    .id("term-other-projects-btn")
                    .debug_selector(|| "term-other-projects-btn".to_owned())
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex_shrink_0()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(others_open || global_full, |d| {
                        d.bg(palette.row_selected).text_color(palette.text_primary)
                    })
                    .when(!others_open && !global_full, |d| {
                        d.bg(palette.subcard)
                            .text_color(palette.text_muted)
                            .hover(|s| s.bg(palette.row_hover).text_color(palette.text_secondary))
                    })
                    .on_click(cx.listener(|dock, _, window, cx| {
                        dock.toggle_header_menu(HeaderMenu::OtherProjects, window, cx);
                    }))
                    .child(format!("+{other_count} other")),
            )
        })
        .child(
            panel_icon_button("term-new-session", IconName::Plus, new_label)
                .debug_selector(|| "term-new-session".to_owned())
                .disabled(capacity.is_err() && !(global_full && other_count > 0))
                .on_click(cx.listener(|dock, _, window, cx| {
                    dock.spawn_session(None, true, cx);
                    window.focus(&dock.focus_handle, cx);
                })),
        )
        .child(
            div()
                .relative()
                .child(bounds_tracker(dock.shell_menu_button.clone()))
                .child(
                    panel_icon_button("term-shells", IconName::ChevronDown, "Launch Profile…")
                        .debug_selector(|| "term-shells".to_owned())
                        .on_click(cx.listener(|dock, _, window, cx| {
                            dock.toggle_header_menu(HeaderMenu::Shells, window, cx);
                        })),
                ),
        )
        .when_some(dock.active_tab_id(), |row, tab_id| {
            row.child(
                panel_icon_button("term-kill", AssetIcon::Trash, "Kill Terminal")
                    .debug_selector(move || format!("term-tab-close-{tab_id}"))
                    .on_click(cx.listener(move |dock, event, _, cx| {
                        dock.kill_clicked_tab(tab_id, event, cx);
                    })),
            )
        })
}

pub(super) fn render_terminal_status_body(
    status: Option<&super::TerminalStatus>,
    pad_x: f32,
    pad_y: f32,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> gpui::AnyElement {
    if let Some(super::TerminalStatus::Error(err)) = status {
        h_flex()
            .debug_selector(|| "term-error-state".to_owned())
            .px(px(pad_x))
            .py(px(pad_y))
            .gap(px(8.0))
            .items_center()
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(px(14.0))
                    .text_color(palette.warning),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_primary)
                    .child(err.clone()),
            )
            .child(
                Button::new("term-retry-start")
                    .ghost()
                    .xsmall()
                    .label("Retry")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_or_spawn_tab(true, cx);
                    })),
            )
            .into_any_element()
    } else {
        h_flex()
            .debug_selector(|| "term-starting-state".to_owned())
            .px(px(pad_x))
            .py(px(pad_y))
            .gap(px(7.0))
            .items_center()
            .child(crate::loading::render_spinner(
                "term-starting-spinner",
                crate::loading::SpinnerSize::Sm,
                palette.text_muted,
                true,
            ))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_muted)
                    .child("Starting terminal…"),
            )
            .into_any_element()
    }
}
