use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::ThreadsPage;
use super::super::details::SubagentLine;
use super::super::layout::Layout;
use super::super::rows::{
    RowLook, render_more_button, render_peek_button, row_group, thread_menu_at_pointer,
};
use super::super::subagent_row::open_thread_subagent;
use super::super::table::TableThread;
use super::Grouping;
use super::lanes::{DraggedCard, render_card_host_meta};
use crate::theme::harness_mark;
use crate::ui::{Status, inline_pill, project_mark, status_label, unread_dot};

impl ThreadsPage {
    pub(super) fn render_card(
        &self,
        lane: usize,
        card: usize,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let lane = self.board.lanes.get(lane);
        let Some(index) = lane.and_then(|lane| lane.threads.get(card)) else {
            return div().into_any_element();
        };
        let thread = &self.table.threads[*index];
        let id = &thread.row.thread.thread_id;
        let look = self.row_look(id, layout, window, cx);
        let palette = look.palette;
        let dragged = self.board.destination(thread).map(|to| DraggedCard {
            thread_id: id.clone(),
            title: thread.title.clone(),
            to: self.board.lanes[to].key.clone(),
            palette,
        });
        let (open_id, selector) = (id.clone(), format!("thread-card-{id}"));
        let update = thread.latest_update(
            self.state.read(cx),
            self.details.get(id).map(|details| &**details),
        );
        let expanded = self.expanded.contains(id);
        let details = self.details.get(id);
        let subagents = details.map_or(&[][..], |details| &details.subagents);
        let shown = if expanded { subagents } else { &[] };
        div()
            .pb(px(12.0))
            .child(
                v_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .p(px(10.0))
                    .pl(px(15.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(if look.focused {
                        palette.accent
                    } else {
                        palette.hairline_strong
                    })
                    .bg(if look.selected {
                        palette.row_selected
                    } else {
                        palette.surface_elevated
                    })
                    .cursor_pointer()
                    .when(!look.selected, |card| {
                        card.hover(move |style| style.bg(palette.row_hover))
                    })
                    .group(row_group(id))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.click_item(&open_id, window, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, thread_menu_at_pointer(id, cx))
                    .when_some(dragged, |card, dragged| {
                        card.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    })
                    .child(self.render_card_place(thread, &look, cx))
                    .child(
                        div()
                            .mt(px(8.0))
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_size(px(15.0))
                            .line_height(px(21.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(thread.title.clone()),
                    )
                    .when(!update.is_empty(), |card| {
                        card.child(
                            div()
                                .mt(px(5.0))
                                .line_clamp(2)
                                .text_ellipsis()
                                .text_size(px(13.0))
                                .line_height(px(19.0))
                                .text_color(palette.text_secondary)
                                .child(update),
                        )
                    })
                    .children(self.render_card_actions(thread, subagents.len(), &look, cx))
                    .children(shown.iter().enumerate().map(|(line, subagent)| {
                        render_card_subagent(
                            id,
                            &thread.host_name,
                            subagent,
                            line + 1 == shown.len(),
                            &look,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_card_place(
        &self,
        thread: &TableThread,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = look.palette;
        let id = &thread.row.thread.thread_id;
        let details = look.details;
        let first = match (self.board.grouping, thread.status) {
            (Grouping::Status | Grouping::Host, _) => details.project.then(|| {
                h_flex()
                    .min_w_0()
                    .gap(px(6.0))
                    .items_center()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_body)
                    .child(project_mark(&thread.project, px(16.0), &palette))
                    .child(div().min_w_0().truncate().child(thread.project.clone()))
            }),
            (Grouping::Project, Some(status)) => details.shows(status).then(|| {
                let id = SharedString::from(format!("card-status-{id}"));
                status_label(id, status, &palette)
            }),
            (Grouping::Project, None) => details.status.then(|| div().child("Not started")),
        };
        let show_host = details.computer && self.board.grouping != Grouping::Host;
        let dot = first.is_some() && show_host;
        h_flex()
            .h(px(24.0))
            .gap(px(6.0))
            .items_center()
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .children(first)
            .when(dot, |place| place.child("·"))
            .when(show_host, |place| {
                place.child(render_card_host_meta(
                    thread.row.host_id,
                    thread.host_name.clone(),
                    thread.row.offline_cached,
                    &palette,
                ))
            })
            .child(div().flex_1())
            .child(
                render_peek_button(id, look, cx)
                    .size(px(24.0))
                    .when(!look.selected, |button| {
                        button
                            .invisible()
                            .group_hover(row_group(id), |style| style.visible())
                    }),
            )
            .children(
                details
                    .mark(thread.mark)
                    .map(|mark| harness_mark(&mark, 12.0, &palette)),
            )
            .children(unread_dot(
                &thread.row.thread.thread_id,
                thread.shows_unread() && details.status,
                &palette,
            ))
            .children(
                details
                    .age(thread.row.thread.updated_at, look.now_ms)
                    .map(|age| div().flex_shrink_0().text_size(px(11.5)).child(age)),
            )
            .child(render_more_button(id, look, cx).size(px(24.0)))
            .into_any_element()
    }

    fn render_card_actions(
        &self,
        thread: &TableThread,
        subagents: usize,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let palette = look.palette;
        let id = &thread.row.thread.thread_id;
        let action = match thread.status {
            Some(Status::NeedsInput) => {
                let background = palette.warning.opacity(0.08);
                Some(("Answer", None, palette.warning, background))
            }
            Some(Status::Review) => {
                let icon = Icon::new(AssetIcon::ArrowUpRight).size(px(12.0));
                let (text, background) = (palette.accent_text, palette.accent_surface);
                Some(("Review", Some(icon), text, background))
            }
            _ => None,
        };
        let failed = thread.status == Some(Status::Failed) && action.is_none();
        let failed = failed && self.board.grouping == Grouping::Status;
        if action.is_none() && subagents == 0 && !failed {
            return None;
        }
        let asks = thread.status == Some(Status::NeedsInput);
        let row = h_flex()
            .mt(px(11.0))
            .h(px(26.0))
            .items_center()
            .justify_between()
            .child(self.render_subagent_count(id, subagents, look, cx))
            .when(failed, |row| {
                let id = SharedString::from(format!("card-status-{id}"));
                row.child(status_label(id, Status::Failed, &palette))
            })
            .children(action.map(|(label, icon, text, background)| {
                let (open_id, selector) = (id.clone(), format!("thread-answer-{id}"));
                inline_pill()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .role(Role::Button)
                    .aria_label(label)
                    .border_1()
                    .border_color(transparent_black())
                    .bg(background)
                    .text_color(text)
                    .when(look.selected, |button| button.tab_index(0))
                    .hover(|style| style.opacity(0.85))
                    .focus_visible(move |style| style.border_color(palette.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if asks {
                            this.show_in_peek(&open_id, window, cx);
                        } else {
                            this.open_item(&open_id, cx);
                        }
                    }))
                    .child(label)
                    .children(icon)
            }));
        Some(row.into_any_element())
    }

    fn render_subagent_count(
        &self,
        thread_id: &str,
        count: usize,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        if count == 0 {
            return div().into_any_element();
        }
        let palette = look.palette;
        let expanded = self.expanded.contains(thread_id);
        let icon = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let (id, selector) = (thread_id.to_owned(), format!("thread-expand-{thread_id}"));
        let label = match count {
            1 => "1 subagent".to_owned(),
            count => format!("{count} subagents"),
        };
        inline_pill()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(expanded)
            .ml(px(-6.0))
            .px(px(5.0))
            .gap(px(7.0))
            .border_1()
            .border_color(transparent_black())
            .text_size(px(12.5))
            .text_color(palette.text_body)
            .when(look.selected, |button| button.tab_index(0))
            .hover(move |style| style.bg(palette.fill_soft))
            .focus_visible(move |style| style.border_color(palette.accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_expanded(&id, !expanded, cx);
            }))
            .child(
                Icon::new(icon)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(label)
            .into_any_element()
    }

    fn open_card_subagent(&self, thread_id: &str, line_id: &str, cx: &mut Context<Self>) {
        let threads = &self.table.threads;
        let thread = threads
            .iter()
            .map(|thread| &thread.row.thread)
            .find(|thread| thread.thread_id == thread_id);
        let details = self.details.get(thread_id);
        let line = details.and_then(|details| details.subagents.iter().find(|l| l.id == line_id));
        if let (Some(thread), Some(line)) = (thread, line) {
            open_thread_subagent(self, &thread.project_id, thread_id, line, cx);
        }
    }
}

fn render_card_subagent(
    thread_id: &str,
    host_name: &SharedString,
    subagent: &SubagentLine,
    last: bool,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> AnyElement {
    let palette = look.palette;
    let branch = palette.text_muted.opacity(0.5);
    let (thread_id, line_id) = (thread_id.to_owned(), subagent.id.clone());
    let selector = format!("card-subagent-{line_id}");
    h_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(subagent.name.clone())
        .relative()
        .h(px(32.0))
        .pl(px(23.0))
        .pr(px(6.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(transparent_black())
        .when(look.selected, |row| row.tab_index(0))
        .hover(move |style| style.bg(palette.fill_soft))
        .focus_visible(move |style| style.border_color(palette.accent))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.open_card_subagent(&thread_id, &line_id, cx);
        }))
        .child(
            div()
                .absolute()
                .left(px(5.0))
                .top_0()
                .w(px(11.0))
                .h(px(16.0))
                .border_l_1()
                .border_b_1()
                .border_color(branch),
        )
        .when(!last, |row| {
            row.child(
                div()
                    .absolute()
                    .left(px(5.0))
                    .top_0()
                    .bottom(px(-1.0))
                    .w(px(1.0))
                    .bg(branch),
            )
        })
        .child(subagent.status.icon(&palette).size(px(13.0)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(palette.text_body)
                .child(subagent.name.clone()),
        )
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(120.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(host_name.clone()),
        )
        .into_any_element()
}
