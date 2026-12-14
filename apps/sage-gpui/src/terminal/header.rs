//! Clean header bar for the Editor-mode bottom terminal dock (`T4`).
//!
//! Renders terminal tabs (terminal glyph + live shell title + hover close `x`), `+` immediately
//! after the last tab, optional other-projects menu when background terminals exist, and a close
//! icon button. Copy/Paste/Select all/Clear live in the right-click context menu (`menu.rs`).

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{
    Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};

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
                    ("Starting...".to_owned(), false)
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
        self.rename_input
            .update(cx, |input, cx| input.set_value(current, window, cx));
        cx.notify();
    }

    pub(crate) fn commit_rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab_id) = self.renaming_tab.take() else {
            return;
        };
        let next = self.rename_input.read(cx).value().trim().to_owned();
        if let Some(tab) = self.sessions.get_mut(&tab_id) {
            tab.custom_title = (!next.is_empty()).then_some(next);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }
}

use crate::theme::SagePalette;

use super::TerminalDock;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::registry::TerminalCapacityError;

const HEADER_HEIGHT: f32 = 36.0;

pub(super) fn render_header(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let state = dock.state.clone();
    let active_project = dock.active_project_key();
    let spawn_capacity = dock.registry.can_spawn_for(&active_project);

    h_flex()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(8.0))
        .bg(palette.card)
        .border_b_1()
        .border_color(palette.hairline)
        .child(render_tab_strip(
            dock,
            &active_project,
            palette,
            spawn_capacity,
            cx,
        ))
        .child(
            Button::new("term-close-dock")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Close)
                .tooltip("Close Terminal (Ctrl+`)")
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
            let label = if is_pending {
                "Starting...".to_owned()
            } else {
                dock.sessions
                    .get(&tab_id)
                    .map(|t| t.display_label().to_owned())
                    .unwrap_or_else(|| "Terminal".to_owned())
            };
            let fg = if active {
                palette.text_primary
            } else {
                palette.text_muted
            };
            let group_name = SharedString::from(format!("grp-term-tab-{tab_id}"));
            let is_renaming = dock.renaming_tab == Some(tab_id);
            let rename_input = dock.rename_input.clone();
            h_flex()
                .id(("term-tab", tab_id))
                .group(group_name.clone())
                .items_center()
                .gap(px(5.0))
                .h(px(28.0))
                .px(px(7.0))
                .rounded(px(7.0))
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
            Button::new("term-new-session")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Plus)
                .disabled(!can_click_add)
                .tooltip(add_tooltip)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.spawn_session(None, cx);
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.other_projects_menu_open = !this.other_projects_menu_open;
                        cx.notify();
                    }))
                    .child(label),
            )
        })
}

pub(super) fn render_other_projects_popover(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Option<AnyElement> {
    if !dock.other_projects_menu_open {
        return None;
    }
    let active_project = dock.active_project_key();
    let others = dock.registry.other_project_tabs(&active_project);
    if others.is_empty() {
        return None;
    }
    let project_names: std::collections::HashMap<String, String> = {
        let snap = dock.state.read(cx);
        snap.projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect()
    };

    let mut list = v_flex()
        .id("term-other-projects-list")
        .gap(px(2.0))
        .max_h(px(154.0))
        .overflow_y_scroll();
    for (tab_id, pid, is_pending, ended) in others {
        let proj_name = if pid == HOME_TERMINAL_PROJECT_ID {
            "Home".to_owned()
        } else {
            project_names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| pid.clone())
        };
        let shell_label = if is_pending {
            "Starting...".to_owned()
        } else {
            dock.sessions
                .get(&tab_id)
                .map(|t| t.display_label().to_owned())
                .unwrap_or_else(|| "Terminal".to_owned())
        };
        let status = if ended { " · exited" } else { "" };
        list = list.child(
            h_flex()
                .id(("term-other-row", tab_id))
                .h(px(26.0))
                .px(px(6.0))
                .gap(px(6.0))
                .rounded(px(6.0))
                .items_center()
                .hover(|s| s.bg(palette.row_hover))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(palette.text_primary)
                        .child(format!("{proj_name} · {shell_label}{status}")),
                )
                .child(
                    Button::new(("term-other-close", tab_id))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip("Close background terminal")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(tab_id, cx);
                        })),
                ),
        );
    }

    Some(
        v_flex()
            .id("term-other-projects-popover")
            .absolute()
            .top(px(HEADER_HEIGHT + 2.0))
            .left(px(8.0))
            .w(px(280.0))
            .max_h(px(190.0))
            .p(px(6.0))
            .gap(px(4.0))
            .rounded(px(10.0))
            .bg(palette.popover)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .px(px(6.0))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("Terminals in other projects"),
                    )
                    .child(
                        Button::new("term-other-close-all")
                            .ghost()
                            .xsmall()
                            .compact()
                            .label("Close all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_all_other_project_tabs(cx);
                            })),
                    ),
            )
            .child(list)
            .into_any_element(),
    )
}
