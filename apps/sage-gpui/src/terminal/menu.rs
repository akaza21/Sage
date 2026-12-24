//! Right-click terminal context menu and multi-line paste guard bar (`T4`, `T5`).

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::TerminalDock;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::header::HEADER_HEIGHT;
use super::header_menu::{HeaderMenu, dock_item};
use crate::ui::{ContextMenu, ghost_icon_button};

pub(super) fn render_other_projects_popover(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Option<AnyElement> {
    if dock.header_menu != Some(HeaderMenu::OtherProjects) {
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
                    .on_click(cx.listener(move |this, event, _, cx| {
                        cx.stop_propagation();
                        this.kill_clicked_tab(tab_id, event, cx);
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
                        .tab_stop(false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_all_other_project_tabs(cx);
                        })),
                ),
        )
        .child(list);
    let this = cx.weak_entity();
    let anchor = div().absolute().top(px(HEADER_HEIGHT + 2.0)).right(px(8.0));
    Some(render_anchored_popover(
        HeaderMenu::OtherProjects.id(),
        anchor,
        dock.with_menu_keys(card),
        move |cx| {
            this.update(cx, TerminalDock::close_header_menu)
                .unwrap_or(false)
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
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> AnyElement {
    let has_tab = dock.active_tab().is_some();
    let item = |id: &'static str, label, run: fn(&mut TerminalDock, &mut Context<TerminalDock>)| {
        dock_item(id, label, cx, move |dock, window, cx| {
            run(dock, cx);
            window.focus(&dock.focus_handle, cx);
        })
        .only_if(has_tab)
    };
    let groups = vec![
        vec![
            item("term-ctx-copy", "Copy", |dock, cx| dock.copy_selection(cx))
                .icon(IconName::Copy)
                .keys(crate::platform::label("Cmd+C", "Ctrl+Shift+C")),
            item("term-ctx-paste", "Paste", TerminalDock::paste_clipboard)
                .icon(IconName::FileText)
                .keys(crate::platform::label("Cmd+V", "Ctrl+V")),
            item(
                "term-ctx-select-all",
                "Select all",
                TerminalDock::select_all_active,
            ),
        ],
        vec![
            item(
                "term-ctx-clear",
                "Clear scrollback",
                TerminalDock::clear_active,
            )
            .icon(IconName::Delete),
        ],
    ];
    let this = cx.weak_entity();
    let close = move |cx: &mut App| {
        let _ = this.update(cx, |dock, cx| {
            dock.context_menu_pos = None;
            cx.notify();
        });
    };
    ContextMenu::new("term-context-menu", pos.into(), groups)
        .width(204.0)
        .render(palette, window, close, cx)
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
