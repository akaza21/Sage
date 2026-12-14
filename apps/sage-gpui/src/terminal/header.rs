//! Razor-thin `32px` `sage-ui-refresh` header bar for `TerminalDock`.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex};

use crate::theme::SagePalette;

use super::TerminalDock;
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
    let can_add_tab = spawn_capacity.is_ok();
    let add_tooltip = match spawn_capacity {
        Ok(()) => "New Terminal Tab",
        Err(cap) => cap.message(),
    };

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
                .disabled(!can_add_tab)
                .tooltip(add_tooltip)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.spawn_session(None, cx);
                    window.focus(&this.focus_handle, cx);
                })),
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
