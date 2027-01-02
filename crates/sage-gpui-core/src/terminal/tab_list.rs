use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::TerminalDock;
use crate::theme::{SagePalette, ui_px};
use crate::ui::ghost_icon_button;

const LIST_WIDTH_PX: f32 = 160.0;
const SHORT_NAME_CHARS: usize = 14;

#[derive(Clone, Copy)]
struct TerminalTabDrag(usize);

struct TabName {
    label: String,
    tooltip: Option<String>,
    can_rename: bool,
}

impl TerminalDock {
    fn shown_tab_ids(&self) -> Vec<usize> {
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        let tabs = self.registry.tabs_of_host(host_id, &project);
        tabs.map(|slot| slot.tab_id).collect()
    }

    pub(super) fn move_tab(&mut self, tab_id: usize, down: bool, cx: &mut Context<Self>) {
        let tab_ids = self.shown_tab_ids();
        let at = tab_ids.iter().position(|id| *id == tab_id);
        let next = at.and_then(|at| {
            if down {
                Some(at + 1)
            } else {
                at.checked_sub(1)
            }
        });
        if let Some(to) = next.and_then(|next| tab_ids.get(next)) {
            self.reorder_tab(tab_id, *to, cx);
        }
    }

    fn tab_name(&self, tab_id: usize) -> TabName {
        let tab = self.sessions.get(&tab_id);
        let label = tab.map_or_else(|| "Starting…".to_owned(), |tab| tab.display_label());
        TabName {
            tooltip: tab
                .and_then(|tab| tab.tab_tooltip())
                .or_else(|| (label.chars().count() > SHORT_NAME_CHARS).then(|| label.clone())),
            label,
            can_rename: tab.is_some(),
        }
    }

    fn render_name(
        &self,
        tab_id: usize,
        label: String,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.renaming_tab != Some(tab_id) {
            return div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(label)
                .into_any_element();
        }
        div()
            .flex_1()
            .min_w(px(110.0))
            .rounded(px(3.0))
            .border_1()
            .border_color(palette.accent)
            .bg(palette.input_bg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|dock, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key.eq_ignore_ascii_case("escape") {
                    dock.cancel_rename_tab(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                Input::new(&self.rename_input)
                    .xsmall()
                    .appearance(false)
                    .bordered(false)
                    .text_size(ui_px(12.0))
                    .p_0(),
            )
            .into_any_element()
    }

    pub(super) fn render_only_name(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab_id = self.active_tab_id()?;
        let name = self.tab_name(tab_id);
        let selector = if name.label == "Scratch" {
            format!("term-tab-scratch-{tab_id}")
        } else {
            format!("term-tab-{tab_id}")
        };
        let can_rename = name.can_rename && self.shown_tab_ids().len() == 1;
        let label = if can_rename {
            self.render_name(tab_id, name.label, palette, cx)
        } else {
            div()
                .min_w_0()
                .truncate()
                .child(name.label)
                .into_any_element()
        };
        let shown = h_flex()
            .id("term-name")
            .debug_selector(move || selector)
            .min_w_0()
            .max_w(px(260.0))
            .px(px(6.0))
            .gap(px(6.0))
            .text_size(ui_px(12.0))
            .text_color(palette.text_secondary)
            .when_some(name.tooltip, |name, tip| {
                name.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .when(can_rename, |name| {
                name.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(
                        cx.listener(move |dock, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                dock.start_rename_tab(tab_id, window, cx);
                            }
                        }),
                    )
            })
            .child(terminal_icon())
            .child(label);
        Some(shown.into_any_element())
    }

    pub(super) fn render_tab_list(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab_ids = self.shown_tab_ids();
        if tab_ids.len() < 2 {
            return None;
        }
        let rows: Vec<_> = tab_ids
            .into_iter()
            .map(|tab_id| self.render_tab_row(tab_id, palette, cx))
            .collect();
        let list = v_flex()
            .id("term-tab-list")
            .debug_selector(|| "term-tab-list".to_owned())
            .w(px(LIST_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .pt(px(2.0))
            .px(px(4.0))
            .border_l_1()
            .border_color(palette.hairline)
            .overflow_y_scroll()
            .children(rows);
        Some(list.into_any_element())
    }

    fn render_tab_row(
        &self,
        tab_id: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self.tab_name(tab_id);
        let active = self.active_tab_id() == Some(tab_id);
        let group = SharedString::from(format!("term-row-{tab_id}"));
        let selector = group.to_string();
        h_flex()
            .id(("term-row", tab_id))
            .debug_selector(move || selector)
            .group(group.clone())
            .role(Role::Tab)
            .aria_label(name.label.clone())
            .aria_selected(active)
            .tab_index(0)
            .h(px(22.0))
            .flex_shrink_0()
            .pl(px(4.0))
            .pr(px(2.0))
            .gap(px(5.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(transparent_black())
            .text_size(ui_px(13.0))
            .text_color(palette.text_secondary)
            .cursor_pointer()
            .hover(move |row| row.bg(palette.row_hover))
            .focus_visible(move |row| row.border_color(palette.accent))
            .when(active, |row| {
                row.bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .when_some(name.tooltip, |row, tip| {
                row.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_key_down(
                cx.listener(move |dock, event: &gpui::KeyDownEvent, window, cx| {
                    let keys = &event.keystroke;
                    match keys.key.as_str() {
                        _ if dock.renaming_tab == Some(tab_id) => return,
                        "f2" => dock.start_rename_tab(tab_id, window, cx),
                        "up" if keys.modifiers.shift => dock.move_tab(tab_id, false, cx),
                        "down" if keys.modifiers.shift => dock.move_tab(tab_id, true, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .on_drag(TerminalTabDrag(tab_id), |_, _, _, cx| {
                cx.new(|_| gpui::Empty)
            })
            .drag_over::<TerminalTabDrag>(move |row, _, _, _| row.bg(palette.accent_surface))
            .on_drop(cx.listener(move |dock, drag: &TerminalTabDrag, _, cx| {
                dock.reorder_tab(drag.0, tab_id, cx);
            }))
            .on_click(
                cx.listener(move |dock, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() >= 2 && name.can_rename {
                        dock.start_rename_tab(tab_id, window, cx);
                    } else {
                        dock.select_tab(tab_id, window, cx);
                    }
                }),
            )
            .child(terminal_icon())
            .child(self.render_name(tab_id, name.label, palette, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .invisible()
                    .group_hover(group, |actions| actions.visible())
                    .child(
                        ghost_icon_button(
                            ("term-row-kill", tab_id),
                            Icon::new(AssetIcon::Trash).size(px(13.0)),
                            "Kill Terminal",
                        )
                        .debug_selector(move || format!("term-row-kill-{tab_id}"))
                        .on_click(cx.listener(
                            move |dock, event, _, cx| {
                                cx.stop_propagation();
                                dock.kill_clicked_tab(tab_id, event, cx);
                            },
                        )),
                    ),
            )
            .into_any_element()
    }
}

fn terminal_icon() -> Icon {
    Icon::new(IconName::SquareTerminal)
        .size(px(13.0))
        .flex_shrink_0()
}
