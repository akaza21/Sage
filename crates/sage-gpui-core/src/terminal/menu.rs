use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, Point, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{closing, popover_surface, render_anchored_popover};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::TerminalDock;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::header::HEADER_HEIGHT;
use super::header_menu::{HeaderMenu, dock_item};
use super::registry::TabPhase;
use crate::ui::{ContextMenu, ghost_icon_button, tinted_icon, words};

pub(super) fn render_other_projects_popover(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Option<AnyElement> {
    if dock.header_menu != Some(HeaderMenu::OtherProjects) {
        return None;
    }
    let host_id = dock.active_host_id();
    let active_project = dock.active_project_key();
    let others = dock.registry.tabs_outside_host(host_id, &active_project);
    if others.is_empty() {
        return None;
    }
    let rows = others.into_iter().map(|slot| {
        let (tab_id, project_id) = (slot.tab_id, &slot.project_id);
        let mut projects = dock.state.read(cx).projects.iter();
        let project = match projects.find(|project| project.id == *project_id) {
            Some(project) => &project.name,
            None if project_id == HOME_TERMINAL_PROJECT_ID => "Home",
            None => project_id,
        };
        let shell = dock.slot_label(slot);
        let ended = match slot.phase {
            TabPhase::Ended => " · exited",
            _ => "",
        };
        let close = ghost_icon_button(
            ("term-other-close", tab_id),
            IconName::Close,
            "Close background terminal",
        )
        .on_click(cx.listener(move |dock, event, _, cx| {
            cx.stop_propagation();
            dock.kill_clicked_tab(tab_id, event, cx);
        }));
        let name = format!("{project} · {shell}{ended}");
        h_flex()
            .id(("term-other-row", tab_id))
            .h(px(26.0))
            .px(px(6.0))
            .gap(px(6.0))
            .rounded(px(6.0))
            .hover(|row| row.bg(palette.row_hover))
            .child(
                words(11.5, palette.text_primary, name)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(close)
    });
    let list = v_flex()
        .id("term-other-projects-list")
        .gap(px(2.0))
        .max_h(px(154.0))
        .overflow_y_scroll()
        .children(rows);

    let card = popover_surface(&palette)
        .w(px(280.0))
        .max_h(px(190.0))
        .p(px(6.0))
        .gap(px(4.0))
        .child(
            h_flex()
                .px(px(6.0))
                .justify_between()
                .child(words(
                    11.0,
                    palette.text_muted,
                    "Terminals in other projects",
                ))
                .child(
                    Button::new("term-other-close-all")
                        .ghost()
                        .xsmall()
                        .compact()
                        .label("Close all")
                        .tab_stop(false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_tabs_of_other_projects(cx);
                        })),
                ),
        )
        .child(list);
    let anchor = div().absolute().top(px(HEADER_HEIGHT + 2.0)).right(px(8.0));
    Some(render_anchored_popover(
        HeaderMenu::OtherProjects.id(),
        anchor,
        dock.with_menu_keys(card),
        closing(&cx.entity(), |dock| dock.header_menu.take().is_some()),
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
            .icon(AssetIcon::Trash),
        ],
    ];
    let close = closing(&cx.entity(), |dock| dock.context_menu_pos.take().is_some());
    ContextMenu::new("term-context-menu", pos.into(), groups)
        .width(204.0)
        .render(palette, window, close, cx)
}

pub(super) fn render_paste_guard_bar(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Option<impl IntoElement> {
    let text = dock.pending_paste.as_deref()?;
    let total = text.lines().count().max(1);
    let shown = text.lines().take(MAX_PASTE_PREVIEW_LINES).map(|line| {
        let cut = line.char_indices().nth(MAX_PASTE_PREVIEW_CHARS);
        cut.map_or_else(|| line.to_owned(), |(at, _)| format!("{}…", &line[..at]))
    });
    let mut preview = shown.collect::<Vec<_>>().join("\n");
    if total > MAX_PASTE_PREVIEW_LINES {
        let more = total - MAX_PASTE_PREVIEW_LINES;
        preview.push_str(&format!("\n… +{more} more lines"));
    }
    let question = format!("Paste {total} lines into terminal? Each line may run immediately.");
    let answer = |id: &'static str, label: &'static str, pastes: bool| {
        Button::new(id)
            .xsmall()
            .label(label)
            .on_click(cx.listener(move |dock, _, window, cx| {
                if pastes {
                    dock.confirm_pending_paste(cx);
                }
                dock.pending_paste = None;
                window.focus(&dock.focus_handle, cx);
                cx.notify();
            }))
    };
    let bar = v_flex()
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
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(tinted_icon(IconName::TriangleAlert, 13.0, palette.warning))
                        .child(words(12.0, palette.text_primary, question)),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(answer("term-paste-guard-cancel", "Cancel", false).ghost())
                        .child(answer("term-paste-guard-confirm", "Paste", true).primary()),
                ),
        )
        .child(
            words(11.0, palette.text_secondary, preview)
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .bg(palette.subcard)
                .font_family(MONO_FONT_FAMILY),
        );
    Some(bar)
}
