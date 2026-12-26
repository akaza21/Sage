use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, h_flex, v_flex, v_virtual_list};

use super::super::peek::width_beside_page;
use super::super::row_details::RowDetails;
use super::super::{FRAME_PAD_PX, rail_width};
use super::ThreadsPage;
use super::filter::ProjectFilter;
use super::layout::Layout;
use super::subagent_row::render_subagent;
use super::table::{HOST_HEADER_PX, Item, THREAD_ROW_PX};
use crate::loading::{render_delayed_loading_box, render_load_error_box};
use crate::popover::bounds_tracker;
use crate::shell::MarkAllDone;
use crate::state::ActiveOverlay;
use crate::surface::host_popover::host_icon_for;
use crate::theme::SagePalette;
use crate::ui::action_button;

impl ThreadsPage {
    fn render_row(
        &self,
        index: usize,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let look = self.row_look(self.table.key(index), layout, window, cx);
        match &self.table.items[index] {
            Item::HostHeader {
                host_id,
                label,
                connected,
                count,
            } => h_flex()
                .h(px(HOST_HEADER_PX))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .border_b_1()
                .border_color(look.palette.hairline)
                .child(
                    Icon::new(host_icon_for(host_id))
                        .size(px(14.0))
                        .text_color(look.palette.text_secondary),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(look.palette.text_primary)
                        .child(label.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(look.palette.text_muted)
                        .child(count.to_string()),
                )
                .when(!*connected, |hdr| {
                    hdr.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(look.palette.row_hover)
                            .text_size(px(10.5))
                            .text_color(look.palette.text_muted)
                            .child("Offline · cached"),
                    )
                })
                .into_any_element(),
            Item::Thread(thread) => self.render_thread(&self.table.threads[*thread], &look, cx),
            Item::Subagent {
                thread,
                details,
                line,
            } => {
                let last = line + 1 == details.subagents.len();
                let owner = &self.table.threads[*thread];
                render_subagent(
                    &details.subagents[*line],
                    owner.row.host_id,
                    &owner.host_name,
                    last,
                    &look,
                    cx,
                )
            }
        }
    }

    pub(super) fn scroll_page(&mut self, direction: f32, cx: &mut Context<Self>) {
        let step = f32::from(self.scroll.bounds().size.height) - THREAD_ROW_PX;
        let last = f32::from(self.scroll.max_offset().y);
        let top = (-f32::from(self.scroll.offset().y) + direction * step).clamp(0.0, last);
        self.scroll.set_offset(point(px(0.0), px(-top)));
        cx.notify();
    }

    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.focus_list) {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            let overlay: Option<ActiveOverlay> = this.state.read(cx).overlay;
            let typing =
                this.search_focused(window, cx) || this.peek.read(cx).is_typing(window, cx);
            if overlay.is_none() && !typing {
                window.focus(&this.list_focus, cx);
            }
        });
    }

    fn render_table(
        &self,
        layout: Layout,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        v_flex()
            .mt(px(13.0))
            .flex_1()
            .min_h_0()
            .child(render_column_names(
                layout,
                RowDetails::new(self.state.read(cx)),
                palette,
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "threads-list".to_owned())
                    .track_focus(&self.list_focus)
                    .tab_index(0)
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "threads-list",
                            self.table.sizes.clone(),
                            move |this, range, window, cx| {
                                let rows = range
                                    .clone()
                                    .map(|index| this.render_row(index, layout, window, cx))
                                    .collect();
                                this.set_visible(range, cx);
                                rows
                            },
                        )
                        .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }

    fn render_nothing(&self, palette: SagePalette, cx: &Context<Self>) -> AnyElement {
        let list = self.state.read(cx).thread_list();
        let empty = v_flex()
            .track_focus(&self.list_focus)
            .mt(px(40.0))
            .flex_1()
            .items_start()
            .gap(px(12.0));
        if let Some(error) = list.error() {
            let state = self.state.clone();
            let retry = move |cx: &mut App| {
                state.update(cx, |state, cx| state.ensure_thread_list(cx));
            };
            let message = format!("Couldn't load your threads: {error}");
            return empty
                .child(render_load_error_box(
                    "threads-error",
                    message,
                    palette,
                    Some(Box::new(retry)),
                ))
                .into_any_element();
        }
        if !list.loaded() {
            return empty
                .child(render_delayed_loading_box(
                    "threads-loading",
                    8,
                    self.loading.phase(),
                    palette,
                    None,
                ))
                .into_any_element();
        }
        let line = |text: &'static str| {
            div()
                .text_size(px(13.0))
                .text_color(palette.text_secondary)
                .child(text)
        };
        if list.rows().is_empty() {
            let state = self.state.clone();
            return empty
                .debug_selector(|| "threads-none".to_owned())
                .child(line("No threads yet. Start a chat and it shows up here."))
                .child(action_button(
                    "threads-new-chat",
                    "New chat",
                    IconName::Plus,
                    false,
                    palette,
                    move |_, _, cx| {
                        state.update(cx, |state, cx| state.create_new_chat(cx));
                    },
                ))
                .into_any_element();
        }
        let page = cx.weak_entity();
        empty
            .debug_selector(|| "threads-no-match".to_owned())
            .child(line("No threads match."))
            .child(action_button(
                "threads-show-all",
                "Show all threads",
                IconName::Undo2,
                false,
                palette,
                move |_, window, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.show_all_in(ProjectFilter::All, window, cx)
                    });
                },
            ))
            .into_any_element()
    }
}

impl Render for ThreadsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        let state = self.state.read(cx);
        let palette = state.palette();
        let width =
            f32::from(window.viewport_size().width) - rail_width(state.surface_prefs.show_labels);
        let layout = Layout::of_width(width);
        let bounds = Rc::clone(&self.bounds);
        v_flex()
            .id("surface-page-threads")
            .debug_selector(|| "surface-page-threads".to_owned())
            .relative()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &MarkAllDone, _, cx| this.mark_all_done(cx)))
            .on_click(cx.listener(|this, _, window, cx| this.close_peek(window, cx)))
            .child(bounds_tracker(bounds))
            .child(
                v_flex()
                    .size_full()
                    .pt(px(37.0))
                    .px(px(layout.inset()))
                    .child(self.render_header(layout, palette, cx))
                    .child(self.render_filters(layout, palette, cx))
                    .map(|page| {
                        if self.table.items.is_empty() {
                            page.child(self.render_nothing(palette, cx))
                        } else if self.board.shown {
                            let inner = width - FRAME_PAD_PX - 2.0 - 2.0 * layout.inset();
                            let viewport = f32::from(window.viewport_size().width);
                            let peek = self.peeked(cx).and_then(|_| width_beside_page(viewport));
                            page.child(self.render_board(layout, inner, peek.unwrap_or(0.0), cx))
                                .child(self.render_footer(palette, cx))
                        } else {
                            page.child(self.render_table(layout, palette, cx))
                                .child(self.render_footer(palette, cx))
                        }
                    }),
            )
            .child(self.peek.clone())
            .children(self.render_menu(&palette, window, cx))
    }
}

fn render_column_names(
    layout: Layout,
    details: RowDetails,
    palette: SagePalette,
) -> impl IntoElement {
    let columns = layout.columns();
    let name = |width: f32, label: &'static str| {
        div().w(px(width)).flex_shrink_0().truncate().child(label)
    };
    h_flex()
        .h(px(38.0))
        .flex_shrink_0()
        .px(px(8.0))
        .gap(px(columns.gap))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(palette.text_muted)
        .child(div().flex_1().min_w_0().child("Thread"))
        .children(columns.subagents.map(|width| name(width, "Subagents")))
        .children(columns.update.map(|width| {
            div()
                .w(px(width))
                .min_w_0()
                .truncate()
                .child("Latest update")
        }))
        .children(details.status.then(|| name(columns.status, "Status")))
        .children(
            details
                .age
                .then(|| name(columns.updated, "Updated").text_right()),
        )
        .child(div().w(px(columns.actions)).flex_shrink_0())
}
