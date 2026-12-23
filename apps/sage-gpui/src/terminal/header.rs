//! Clean header bar for the Editor-mode bottom terminal dock (`T4`).
//!
//! Renders terminal tabs (terminal glyph + live shell title + hover close `x`), `+` immediately
//! after the last tab, optional other-projects menu when background terminals exist, and a close
//! icon button. Copy/Paste/Select all/Clear live in the right-click context menu (`menu.rs`).

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex};

#[derive(Clone, Copy)]
struct TerminalTabDrag(usize);

impl TerminalDock {
    /// Visible terminal tabs for the active project: `(tab_id, display_label, is_active, ended)`.
    pub(crate) fn visible_tab_headers(&self) -> Vec<(usize, String, bool, bool)> {
        let project_key = self.active_project_key();
        let active_id = self.registry.active_tab_id(&project_key);
        self.registry
            .visible_tab_ids(&project_key)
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

use crate::theme::SagePalette;

use super::TerminalDock;
use super::output::{render_output_actions, render_panel_tabs};
use super::registry::TerminalCapacityError;
use crate::ui::ghost_icon_button;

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
    let active_project = dock.active_project_key();
    let spawn_capacity = dock.registry.can_spawn_for(&active_project);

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
            render_tab_strip(dock, &active_project, palette, spawn_capacity, cx).into_any_element()
        })
        .child(
            ghost_icon_button(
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
            ghost_icon_button(
                "term-close-dock",
                IconName::Close,
                crate::platform::label("Hide Panel (Cmd+J)", "Hide Panel (Ctrl+J)"),
            )
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.terminal_open = false;
                    cx.notify();
                });
            }),
        )
}

fn render_tab_strip(
    dock: &TerminalDock,
    active_project: &str,
    palette: SagePalette,
    spawn_capacity: Result<(), TerminalCapacityError>,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let visible_tabs = dock.registry.visible_tab_ids(active_project);
    let active_tab_id = dock.registry.active_tab_id(active_project);
    let other_count = dock.registry.other_project_tabs(active_project).len();
    let can_add_tab = spawn_capacity.is_ok();
    let global_full = matches!(spawn_capacity, Err(TerminalCapacityError::GlobalLimit));
    let can_click_add = can_add_tab || (global_full && other_count > 0);
    let add_tooltip = match spawn_capacity {
        Ok(()) => "New Terminal",
        Err(cap) => cap.message(),
    };
    let menu_open = dock.other_projects_menu_open;

    h_flex()
        .items_center()
        .gap(px(4.0))
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .children(visible_tabs.into_iter().map(|(tab_id, is_pending)| {
            let active = active_tab_id == Some(tab_id);
            let (label, tab_tip) = if is_pending {
                ("Starting…".to_owned(), None)
            } else {
                dock.sessions
                    .get(&tab_id)
                    .map(|t| (t.display_label().to_owned(), t.tab_tooltip()))
                    .unwrap_or_else(|| ("Terminal".to_owned(), None))
            };
            let fg = if active {
                palette.text_primary
            } else {
                palette.text_muted
            };
            let group_name = SharedString::from(format!("grp-term-tab-{tab_id}"));
            let is_renaming = dock.renaming_tab == Some(tab_id);
            let rename_input = dock.rename_input.clone();
            let debug_tab = if label == "Scratch" {
                format!("term-tab-scratch-{tab_id}")
            } else {
                format!("term-tab-{tab_id}")
            };
            h_flex()
                .id(("term-tab", tab_id))
                .debug_selector(move || debug_tab.clone())
                .group(group_name.clone())
                .when_some(tab_tip, |this, tip| {
                    this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .items_center()
                .gap(px(5.0))
                .h(px(24.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .text_size(px(12.0))
                .cursor_pointer()
                .flex_shrink_0()
                .when(active, |this| {
                    this.bg(palette.row_selected)
                        .text_color(palette.text_primary)
                        .font_medium()
                })
                .when(!active, |this| {
                    this.text_color(palette.text_muted)
                        .hover(|s| s.bg(palette.row_hover).text_color(palette.text_secondary))
                })
                .on_drag(TerminalTabDrag(tab_id), |_, _, _, cx| {
                    cx.new(|_| gpui::Empty)
                })
                .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, _, cx| {
                    this.reorder_tab_by_id(drag.0, tab_id, cx);
                }))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if ev.click_count() >= 2 && !is_pending {
                        this.start_rename_tab(tab_id, window, cx);
                    } else {
                        this.select_tab(tab_id, window, cx);
                    }
                }))
                .child(
                    Icon::new(IconName::SquareTerminal)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(fg),
                )
                .child(if is_renaming {
                    div()
                        .w(px(110.0))
                        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                            if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                                this.cancel_rename_tab(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            Input::new(&rename_input)
                                .xsmall()
                                .appearance(false)
                                .bordered(false)
                                .text_size(px(12.0))
                                .p_0(),
                        )
                        .into_any_element()
                } else {
                    div()
                        .max_w(px(160.0))
                        .truncate()
                        .child(label)
                        .into_any_element()
                })
                .child(
                    div()
                        .id(("term-tab-close", tab_id))
                        .debug_selector(move || format!("term-tab-close-{tab_id}"))
                        .size(px(16.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(!active, |d| {
                            d.invisible().group_hover(group_name, |s| s.visible())
                        })
                        .hover(|h| h.bg(palette.fill_soft))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(tab_id, cx);
                        }))
                        .child(
                            Icon::new(IconName::Close)
                                .size(px(10.0))
                                .text_color(palette.text_muted),
                        ),
                )
        }))
        .child(
            ghost_icon_button("term-new-session", IconName::Plus, add_tooltip)
                .disabled(!can_click_add)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.spawn_session(None, true, cx);
                    window.focus(&this.focus_handle, cx);
                })),
        )
        .when(other_count > 0, |row| {
            let label = format!("+{other_count} other");
            row.child(
                h_flex()
                    .id("term-other-projects-btn")
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex_shrink_0()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(menu_open || global_full, |d| {
                        d.bg(palette.row_selected).text_color(palette.text_primary)
                    })
                    .when(!menu_open && !global_full, |d| {
                        d.bg(palette.subcard)
                            .text_color(palette.text_muted)
                            .hover(|s| s.bg(palette.row_hover).text_color(palette.text_secondary))
                    })
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.other_projects_menu_open =
                            crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                                "term-other-projects",
                                this.other_projects_menu_open,
                                win,
                                cx,
                            );
                        cx.notify();
                    }))
                    .child(label),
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
