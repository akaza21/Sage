//! Right-click terminal context menu and multi-line paste guard bar (`T4`, `T5`).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::popover::{
    PopoverAnchor, PopoverPlacement, clamp_popover_rect, popover_surface, render_anchored_popover,
};
use crate::theme::SagePalette;

use super::TerminalDock;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::header::HEADER_HEIGHT;
use crate::ui::ghost_icon_button;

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
            "Starting…".to_owned()
        } else {
            dock.sessions
                .get(&tab_id)
                .map(|t| t.display_label())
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
                    ghost_icon_button(
                        ("term-other-close", tab_id),
                        IconName::Close,
                        "Close background terminal",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_tab(tab_id, cx);
                    })),
                ),
        );
    }

    let card = popover_surface(&palette)
        .w(px(280.0))
        .max_h(px(190.0))
        .p(px(6.0))
        .gap(px(4.0))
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
        .into_any_element();
    let dismiss_ent = cx.entity();
    let anchor = div().absolute().top(px(HEADER_HEIGHT + 2.0)).left(px(8.0));
    Some(render_anchored_popover(
        "term-other-projects",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if std::mem::take(&mut this.other_projects_menu_open) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    ))
}

const MAX_PASTE_PREVIEW_LINES: usize = 4;
const MAX_PASTE_PREVIEW_CHARS: usize = 100;

pub(super) fn render_context_menu(
    dock: &TerminalDock,
    pos: Point<Pixels>,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> AnyElement {
    let has_tab = dock.active_tab().is_some();
    let geom = dock.viewport_geom.get();
    let placed = clamp_popover_rect(PopoverPlacement {
        anchor: PopoverAnchor::Cursor(f32::from(pos.x), f32::from(pos.y)),
        width: 204.0,
        height: 136.0,
        viewport_w: f32::from(geom.size.width),
        viewport_h: f32::from(geom.size.height),
        container_origin: (0.0, 0.0),
        min_left: 6.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 0.0,
        gap_below: 0.0,
    });
    let (left, top) = (placed.left, placed.top);
    let hover = palette.row_hover;

    let item =
        |id: &'static str, label: &'static str, shortcut: &'static str, icon: Option<IconName>| {
            h_flex()
                .id(id)
                .h(px(26.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .justify_between()
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(if has_tab {
                    palette.text_primary
                } else {
                    palette.text_dim
                })
                .when(has_tab, |el| el.hover(move |s| s.bg(hover)))
                .child(
                    h_flex()
                        .gap(px(7.0))
                        .items_center()
                        .child(if let Some(icon) = icon {
                            Icon::new(icon)
                                .size(px(12.5))
                                .text_color(palette.text_muted)
                                .into_any_element()
                        } else {
                            div().w(px(12.5)).into_any_element()
                        })
                        .child(label),
                )
                .when(!shortcut.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_dim)
                            .child(shortcut),
                    )
                })
        };

    let card = popover_surface(&palette)
        .w(px(204.0))
        .p(px(4.0))
        .gap(px(1.0))
        .child(
            item(
                "term-ctx-copy",
                "Copy",
                crate::platform::label("Cmd+C", "Ctrl+Shift+C"),
                Some(IconName::Copy),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.context_menu_pos = None;
                this.copy_selection(cx);
                window.focus(&this.focus_handle, cx);
                cx.notify();
            })),
        )
        .child(
            item(
                "term-ctx-paste",
                "Paste",
                crate::platform::label("Cmd+V", "Ctrl+V"),
                Some(IconName::FileText),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.context_menu_pos = None;
                this.paste_clipboard(cx);
                window.focus(&this.focus_handle, cx);
                cx.notify();
            })),
        )
        .child(
            item("term-ctx-select-all", "Select all", "", None).on_click(cx.listener(
                |this, _, window, cx| {
                    this.context_menu_pos = None;
                    this.select_all_active(cx);
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                },
            )),
        )
        .child(div().my(px(3.0)).h(px(1.0)).w_full().bg(palette.hairline))
        .child(
            item(
                "term-ctx-clear",
                "Clear scrollback",
                "",
                Some(IconName::Delete),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.context_menu_pos = None;
                this.clear_active(cx);
                window.focus(&this.focus_handle, cx);
                cx.notify();
            })),
        )
        .into_any_element();
    let dismiss_ent = cx.entity();
    let anchor = div().absolute().left(px(left)).top(px(top));
    render_anchored_popover(
        "term-context-menu",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if this.context_menu_pos.take().is_some() {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}

pub(super) fn render_paste_guard_bar(
    pending_text: &str,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> AnyElement {
    let lines: Vec<&str> = pending_text.lines().collect();
    let total_lines = lines.len().max(1);
    let preview: String = lines
        .iter()
        .take(MAX_PASTE_PREVIEW_LINES)
        .map(|line| {
            let trimmed: String = line.chars().take(MAX_PASTE_PREVIEW_CHARS).collect();
            if line.chars().count() > MAX_PASTE_PREVIEW_CHARS {
                format!("{trimmed}…")
            } else {
                trimmed
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let extra = total_lines.saturating_sub(MAX_PASTE_PREVIEW_LINES);

    v_flex()
        .id("term-paste-guard-bar")
        .flex_shrink_0()
        .mx(px(10.0))
        .my(px(6.0))
        .p(px(10.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(13.0))
                                .text_color(palette.warning),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_primary)
                                .child(format!(
                                    "Paste {total_lines} lines into terminal? Each line may run immediately."
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(
                            Button::new("term-paste-guard-cancel")
                                .ghost()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pending_paste = None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("term-paste-guard-confirm")
                                .primary()
                                .xsmall()
                                .label("Paste")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_pending_paste(cx);
                                    window.focus(&this.focus_handle, cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .bg(palette.subcard)
                .font_family(crate::theme::MONO_FONT_FAMILY)
                .text_size(px(11.0))
                .text_color(palette.text_secondary)
                .child(if extra > 0 {
                    format!("{preview}\n… +{extra} more lines")
                } else {
                    preview
                }),
        )
        .into_any_element()
}
