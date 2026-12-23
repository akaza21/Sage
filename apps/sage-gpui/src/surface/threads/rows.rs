use gpui::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;

use super::super::row_details::RowDetails;
use super::super::row_list::{row_action, selectable_row};
use super::ThreadsPage;
use super::graph::subagent_graph;
use super::layout::Layout;
use super::menus::OpenMenu;
use super::subagent_row::render_subagent;
use super::table::{Item, THREAD_ROW_PX, TableThread, thread_title};
use crate::popover::PopoverAnchor;
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{icon_button, status_label};

pub(super) struct RowLook {
    pub(super) layout: Layout,
    pub(super) palette: SagePalette,
    pub(super) details: RowDetails,
    pub(super) host: SharedString,
    pub(super) now_ms: i64,
    pub(super) selected: bool,
    pub(super) focused: bool,
}

impl ThreadsPage {
    pub(super) fn render_row(
        &self,
        index: usize,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let look = self.row_look(self.table.key(index), layout, window, cx);
        match &self.table.items[index] {
            Item::Thread(thread) => self.render_thread(&self.table.threads[*thread], &look, cx),
            Item::Subagent { details, line, .. } => {
                let last = line + 1 == details.subagents.len();
                render_subagent(&details.subagents[*line], last, &look, cx)
            }
        }
    }

    pub(super) fn row_look(
        &self,
        key: &str,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> RowLook {
        let state = self.state.read(cx);
        let selected = self.selected.as_deref() == Some(key);
        RowLook {
            layout,
            palette: state.palette(),
            details: RowDetails::new(state),
            host: state.local_device_name().to_owned().into(),
            now_ms: now_millis(),
            selected,
            focused: selected
                && self.list_focus.is_focused(window)
                && window.last_input_was_keyboard(),
        }
    }

    fn render_thread(
        &self,
        thread: &TableThread,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (palette, columns) = (look.palette, look.layout.columns());
        let id = &thread.row.thread.thread_id;
        let details = self.details.get(id);
        let subagents = details.map_or(&[][..], |details| &details.subagents);
        let place = look.details.place(&thread.project, &look.host);
        let age = look.details.age(thread.row.thread.updated_at, look.now_ms);
        let mark = look.details.mark(thread.mark);
        let status = thread
            .status
            .filter(|status| !look.details.status && look.details.shows(*status))
            .map(|status| {
                let selector = format!("thread-mark-{id}");
                div()
                    .debug_selector(move || selector)
                    .flex_shrink_0()
                    .child(status.icon(&palette))
            });
        row_shell(id, THREAD_ROW_PX, look, cx)
            .border_b_1()
            .border_color(palette.hairline)
            .on_mouse_down(MouseButton::Right, thread_menu_at_pointer(id, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(12.0))
                    .items_center()
                    .child(self.render_chevron(id, !subagents.is_empty(), palette, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                thread_title(thread, look.details, &palette)
                                    .children(status)
                                    .text_size(px(14.0))
                                    .line_height(px(21.0)),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(palette.text_muted)
                                    .child(div().min_w_0().truncate().child(place))
                                    .children(mark.map(|mark| harness_mark(&mark, 12.0, &palette))),
                            ),
                    ),
            )
            .children(columns.subagents.map(|width| {
                div()
                    .w(px(width))
                    .flex_shrink_0()
                    .when(!subagents.is_empty(), |cell| {
                        cell.child(subagent_graph(subagents, &palette))
                    })
                    .when(details.is_some() && subagents.is_empty(), |cell| {
                        cell.debug_selector(|| format!("thread-solo-{id}"))
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child("Solo")
                    })
            }))
            .children(columns.update.map(|width| {
                update_cell(
                    width,
                    thread.latest_update(self.state.read(cx), details.map(|details| &**details)),
                )
                .text_size(px(13.0))
                .text_color(palette.text_secondary)
            }))
            .children(look.details.status.then(|| {
                div()
                    .w(px(columns.status))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .map(|cell| match thread.status {
                        Some(status) => {
                            let id = SharedString::from(format!("thread-status-{id}"));
                            cell.child(status_label(id, status, &palette))
                        }
                        None if thread.row.loaded => cell.child("Not started"),
                        None => cell,
                    })
            }))
            .children(age.map(|age| age_cell(columns.updated, age, palette)))
            .child(self.render_actions(thread, look, cx).w(px(columns.actions)))
            .into_any_element()
    }

    fn render_chevron(
        &self,
        thread_id: &str,
        has_subagents: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        if !has_subagents {
            return div().size(px(19.0)).flex_shrink_0().into_any_element();
        }
        let expanded = self.expanded.contains(thread_id);
        let (icon, label) = if expanded {
            (IconName::ChevronDown, "Hide subagents")
        } else {
            (IconName::ChevronRight, "Show subagents")
        };
        let (id, selector) = (thread_id.to_owned(), format!("thread-expand-{thread_id}"));
        icon_button(
            SharedString::from(selector.clone()),
            Icon::new(icon)
                .size(px(14.0))
                .text_color(palette.text_muted),
            label,
        )
        .debug_selector(move || selector.clone())
        .size(px(19.0))
        .hover(move |style| style.bg(palette.fill_soft))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.set_expanded(&id, !expanded, cx);
        }))
        .into_any_element()
    }

    fn render_actions(&self, thread: &TableThread, look: &RowLook, cx: &Context<Self>) -> Div {
        let (id, palette) = (&thread.row.thread.thread_id, look.palette);
        let menu_open = matches!(
            &self.menu,
            Some(OpenMenu::Thread { thread_id, .. }) if thread_id == id
        );
        let (icon, label) = if thread.done {
            (AssetIcon::Undo2, "Reopen")
        } else {
            (AssetIcon::CircleCheck, "Done")
        };
        let done_id = id.clone();
        h_flex()
            .flex_shrink_0()
            .justify_end()
            .gap(px(4.0))
            .when(!look.selected && !menu_open, |actions| {
                actions
                    .invisible()
                    .group_hover(row_group(id), |style| style.visible())
            })
            .child(render_peek_button(id, look, cx))
            .child(
                row_action(
                    format!("thread-done-{id}"),
                    icon,
                    label,
                    look.selected,
                    palette,
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count() <= 1 {
                        this.toggle_done(&done_id, cx);
                    }
                })),
            )
            .child(render_more_button(id, look, cx))
    }
}

pub(super) fn thread_menu_at_pointer(
    thread_id: &str,
    cx: &Context<ThreadsPage>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let thread_id = thread_id.to_owned();
    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
        let at = event.position;
        let menu = OpenMenu::Thread {
            thread_id: thread_id.clone(),
            anchor: PopoverAnchor::Cursor(f32::from(at.x), f32::from(at.y)),
        };
        this.toggle_menu(menu, window, cx);
    })
}

pub(super) fn render_peek_button(
    thread_id: &str,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let id = thread_id.to_owned();
    row_action(
        format!("thread-peek-{thread_id}"),
        AssetIcon::Eye,
        "Peek",
        look.selected,
        look.palette,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        this.toggle_peek(&id, window, cx);
    }))
}

pub(super) fn render_more_button(
    thread_id: &str,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let id = thread_id.to_owned();
    row_action(
        format!("thread-more-{thread_id}"),
        AssetIcon::Ellipsis,
        "More",
        look.selected,
        look.palette,
    )
    .on_click(cx.listener(move |this, event, window, cx| {
        cx.stop_propagation();
        this.toggle_thread_menu(&id, event, window, cx);
    }))
}

pub(super) fn row_group(key: &str) -> SharedString {
    format!("thread-row-{key}").into()
}

pub(super) fn row_shell(
    key: &str,
    height: f32,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let id = row_group(key);
    let key = key.to_owned();
    selectable_row(id, height, look.selected, look.focused, look.palette)
        .px(px(8.0))
        .gap(px(look.layout.columns().gap))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.click_item(&key, window, cx);
        }))
}

pub(super) fn update_cell(width: f32, text: SharedString) -> Div {
    div().w(px(width)).min_w_0().truncate().child(text)
}

pub(super) fn age_cell(width: f32, age: String, palette: SagePalette) -> Div {
    h_flex()
        .w(px(width))
        .flex_shrink_0()
        .justify_end()
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .child(age)
}
