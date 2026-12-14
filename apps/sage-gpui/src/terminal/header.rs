//! Razor-thin `32px` `sage-ui-refresh` header bar for `TerminalDock`.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::theme::SagePalette;

use super::TerminalDock;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::registry::TerminalCapacityError;

const HEADER_HEIGHT: f32 = 32.0;

pub(super) fn render_header(
    dock: &TerminalDock,
    palette: SagePalette,
    focused: bool,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let state = dock.state.clone();
    let active_project = dock.active_project_key();
    let has_session = dock.active_tab().is_some();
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
            h_flex()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(render_direct_vt_badge(palette, focused, cx))
                .child(
                    action_button(
                        "term-copy",
                        "Copy",
                        has_session,
                        "Copy output (Ctrl+Shift+C)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.copy_visible_output(cx))),
                )
                .child(
                    action_button(
                        "term-paste",
                        "Paste",
                        has_session,
                        "Paste (Ctrl+V / Shift+Insert)",
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.paste_clipboard(cx);
                        window.focus(&this.focus_handle, cx);
                    })),
                )
                .child(
                    action_button("term-clear", "Clear", has_session, "Clear terminal").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.clear_active(cx);
                            window.focus(&this.focus_handle, cx);
                        }),
                    ),
                )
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
                ),
        )
}

fn action_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    tip: &'static str,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .label(label)
        .disabled(!enabled)
        .tooltip(tip)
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
        Ok(()) => "New Terminal Tab",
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
                format!("Starting #{tab_id}...")
            } else {
                dock.sessions
                    .get(&tab_id)
                    .map(|t| t.label.clone())
                    .unwrap_or_else(|| format!("shell #{tab_id}"))
            };
            h_flex()
                .id(("term-tab", tab_id))
                .items_center()
                .gap(px(4.0))
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .text_size(px(11.5))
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_tab(tab_id, window, cx);
                }))
                .child(label)
                .child(
                    Button::new(("term-tab-close", tab_id))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(tab_id, cx);
                        })),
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
            format!("Starting #{tab_id}...")
        } else {
            dock.sessions
                .get(&tab_id)
                .map(|t| t.label.clone())
                .unwrap_or_else(|| format!("shell #{tab_id}"))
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

fn render_direct_vt_badge(
    palette: SagePalette,
    focused: bool,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let dot_color = if focused {
        palette.accent
    } else {
        palette.text_dim
    };
    let text_color = if focused {
        palette.text_secondary
    } else {
        palette.text_muted
    };

    h_flex()
        .id("term-direct-vt-badge")
        .items_center()
        .gap(px(5.0))
        .h(px(20.0))
        .px(px(7.0))
        .rounded(px(999.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .cursor_pointer()
        .on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.focus_handle, cx);
            cx.notify();
        }))
        .child(div().size(px(6.0)).rounded(px(999.0)).bg(dot_color))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(text_color)
                .child("Direct VT"),
        )
}
