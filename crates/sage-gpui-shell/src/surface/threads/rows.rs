use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_host_protocol::id::HostId;

use super::super::row_details::RowDetails;
use super::super::row_list::ListPage as _;
use super::super::row_parts::{
    RowCorners, row_action_look, selectable_row, selectable_row_corners,
};
use super::ThreadsPage;
use super::connector::{
    GROUP_PAD_PX, GROUP_RADIUS_PX, INNER_RADIUS_PX, TRUNK_X_PX, parent_trunk_tail,
};
use super::layout::Layout;
use super::table::{EXPANDED_PARENT_PX, THREAD_ROW_PX, TableThread, thread_title};
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::{
    Labeled as _, first_click, fold_icon, host_chip, icon_button, icon_square, status_label,
    status_mark, tinted_icon,
};

pub(super) struct RowLook {
    pub(super) layout: Layout,
    pub(super) palette: SagePalette,
    pub(super) details: RowDetails,
    pub(super) now_ms: i64,
    pub(super) selected: bool,
    pub(super) focused: bool,
    pub(super) peeked: bool,
}

impl ThreadsPage {
    pub(super) fn row_look(
        &self,
        key: &str,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> RowLook {
        let state = self.state.read(cx);
        let (selected, focused) = self.list.highlight_of(key, window);
        RowLook {
            layout,
            palette: state.palette(),
            details: RowDetails::new(state),
            now_ms: now_millis(),
            selected,
            focused,
            peeked: selected && self.peeked(cx).is_some(),
        }
    }

    pub(super) fn render_thread(
        &self,
        thread: &TableThread,
        expanded_group: bool,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (palette, columns) = (look.palette, look.layout.columns());
        let id = &thread.row.thread.thread_id;
        let details = self.details.get(id);
        let has_sides = !thread.row.side_chats.is_empty();
        let show_host_col = columns.host.is_some() && look.details.computer;
        let place: SharedString = if show_host_col {
            if look.details.project {
                thread.project.clone()
            } else {
                SharedString::default()
            }
        } else {
            look.details.place(&thread.project, &thread.host_name)
        };
        let age = look.details.age(thread.row.settled_at, look.now_ms);
        let mark = look.details.mark(thread.mark);
        let status = thread
            .status
            .filter(|status| !look.details.status && look.details.shows(*status))
            .map(|status| {
                let selector = format!("thread-mark-{id}");
                div()
                    .debug_selector(move || selector)
                    .flex_shrink_0()
                    .child(status_mark(status, &palette))
            });
        let host_selector = format!("thread-host-{id}");
        let base_row = if expanded_group {
            group_row_shell(
                id,
                thread.spoken_title.clone(),
                THREAD_ROW_PX,
                true,
                false,
                look,
                cx,
            )
            .child(parent_trunk_tail(TRUNK_X_PX, 43.0, palette))
        } else {
            row_shell(id, thread.spoken_title.clone(), THREAD_ROW_PX, look, cx)
                .border_b_1()
                .border_color(palette.hairline)
        };
        let row = base_row
            .map(|row| Self::with_menu(row, id, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(12.0))
                    .items_center()
                    .child(self.render_chevron(id, has_sides, palette, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                thread_title(thread, look.details, &palette)
                                    .children(status)
                                    .text_size(ui_px(14.0))
                                    .line_height(ui_px(21.0)),
                            )
                            .when(
                                !place.is_empty()
                                    || mark.is_some()
                                    || (!show_host_col && thread.row.offline_cached),
                                |col| {
                                    col.child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .items_center()
                                            .text_size(ui_px(12.0))
                                            .line_height(ui_px(18.0))
                                            .text_color(palette.text_muted)
                                            .when(!place.is_empty(), |line| {
                                                line.child(div().min_w_0().truncate().child(place))
                                            })
                                            .when(
                                                !show_host_col && thread.row.offline_cached,
                                                |line| {
                                                    line.child(
                                                        div()
                                                            .px(px(5.0))
                                                            .rounded(px(4.0))
                                                            .bg(palette.row_hover)
                                                            .text_size(ui_px(10.0))
                                                            .text_color(palette.text_muted)
                                                            .child("Cached"),
                                                    )
                                                },
                                            )
                                            .children(
                                                mark.map(|mark| {
                                                    harness_mark(&mark, 12.0, &palette)
                                                }),
                                            ),
                                    )
                                },
                            ),
                    ),
            )
            .children(show_host_col.then(|| {
                let width = columns.host.unwrap_or(0.0);
                host_cell(
                    width,
                    thread.row.host_id,
                    thread.host_name.clone(),
                    thread.row.offline_cached && look.layout.shows_cached_badge(),
                    palette,
                )
                .debug_selector(move || host_selector)
            }))
            .children(columns.update.map(|width| {
                update_cell(width, thread.latest_update(self.state.read(cx), details))
                    .text_size(ui_px(13.0))
                    .text_color(palette.text_secondary)
            }))
            .children(look.details.status.then(|| {
                div()
                    .w(px(columns.status))
                    .flex_shrink_0()
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .map(|cell| match thread.status {
                        Some(status) => cell.child(status_label(status, &palette)),
                        None => cell.child(thread.words_without_status),
                    })
            }))
            .children(age.map(|age| age_cell(columns.updated, age, palette)))
            .child(self.render_actions(thread, look, cx).w(px(columns.actions)));

        if expanded_group {
            div()
                .h(px(EXPANDED_PARENT_PX))
                .w_full()
                .pt(px(GROUP_PAD_PX))
                .child(
                    div()
                        .h(px(THREAD_ROW_PX))
                        .w_full()
                        .bg(palette.surface_elevated)
                        .rounded_t(px(GROUP_RADIUS_PX))
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(palette.hairline_strong)
                        .overflow_hidden()
                        .child(row),
                )
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    fn render_chevron(
        &self,
        thread_id: &str,
        has_sides: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        if !has_sides {
            return div().size(px(19.0)).flex_shrink_0().into_any_element();
        }
        let expanded = self.expanded.contains(thread_id);
        let label = if expanded {
            "Hide side threads"
        } else {
            "Show side threads"
        };
        let id = thread_id.to_owned();
        icon_button(
            SharedString::from(format!("thread-expand-{thread_id}")),
            tinted_icon(fold_icon(expanded), 14.0, palette.text_muted),
            label,
        )
        .size(px(19.0))
        .hover(move |style| style.bg(palette.fill_soft))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.set_expanded(&id, !expanded, cx);
        }))
        .into_any_element()
    }

    fn render_actions(&self, thread: &TableThread, look: &RowLook, cx: &Context<Self>) -> Div {
        let id = &thread.row.thread.thread_id;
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
            .when(!look.selected && !self.list.shows_menu(id), |actions| {
                actions
                    .invisible()
                    .group_hover(row_group(id), |style| style.visible())
            })
            .child(render_peek_button(id, look, cx))
            .child(
                self.row_button(id, "done", icon, label, cx, move |this, cx| {
                    this.toggle_done(&done_id, cx);
                }),
            )
            .child(self.more_button(id, cx))
    }
}

pub(super) fn render_peek_button(
    thread_id: &str,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let id = thread_id.to_owned();
    let button = icon_square(
        SharedString::from(format!("thread-peek-{thread_id}")),
        Icon::new(AssetIcon::Eye).size(px(15.0)),
    );
    let button = if look.peeked {
        button.role(Role::Button).aria_label("Peek")
    } else {
        button.labeled("Peek")
    };
    row_action_look(button, look.selected, look.palette).on_click(first_click(cx.listener(
        move |this, _, window, cx| {
            cx.stop_propagation();
            this.toggle_peek(&id, window, cx);
        },
    )))
}

pub(super) fn row_group(key: &str) -> SharedString {
    format!("thread-row-{key}").into()
}

pub(super) fn row_shell(
    key: &str,
    name: SharedString,
    height: f32,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let id = row_group(key);
    let key = key.to_owned();
    selectable_row(id, name, height, look.selected, look.focused, look.palette)
        .px(px(8.0))
        .gap(px(look.layout.columns().gap))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.click_item(&key, window, cx);
        }))
}

pub(super) fn group_row_shell(
    key: &str,
    name: SharedString,
    height: f32,
    top: bool,
    bottom: bool,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    let palette = look.palette;
    let id = row_group(key);
    let key = key.to_owned();
    let hover_bg = if palette.is_dark {
        palette.fill_soft
    } else {
        palette.row_hover
    };
    selectable_row_corners(
        id,
        name,
        height,
        RowCorners {
            top: top.then_some(INNER_RADIUS_PX),
            bottom: bottom.then_some(INNER_RADIUS_PX),
            hover_bg,
        },
        look.selected,
        look.focused,
        palette,
    )
    .px(px(7.0))
    .gap(px(look.layout.columns().gap))
    .on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        this.click_item(&key, window, cx);
    }))
}

pub(super) fn host_cell(
    width: f32,
    host_id: HostId,
    host_name: SharedString,
    show_cached: bool,
    palette: SagePalette,
) -> Div {
    host_chip(host_id, host_name, 13.0, 12.0, None, palette)
        .w(px(width))
        .when(show_cached, |cell| {
            cell.child(
                div()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(palette.row_hover)
                    .text_size(ui_px(10.0))
                    .text_color(palette.text_muted)
                    .child("Cached"),
            )
        })
}

pub(super) fn update_cell(width: f32, text: SharedString) -> Div {
    div().w(px(width)).min_w_0().truncate().child(text)
}

pub(super) fn age_cell(width: f32, age: String, palette: SagePalette) -> Div {
    h_flex()
        .w(px(width))
        .flex_shrink_0()
        .justify_end()
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .child(age)
}
