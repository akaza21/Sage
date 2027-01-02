use gpui::{
    AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::ThreadsPage;
use super::super::connector::tree_connector;
use super::super::layout::Layout;
use super::super::rows::{RowLook, render_peek_button, row_group};
use super::super::side_thread_row::open_side_thread;
use super::super::table::TableThread;
use super::Grouping;
use super::lanes::{DraggedCard, render_card_host_meta};
use crate::surface::row_list::ListPage as _;
use sage_gpui_core::state::SideChat;
use sage_gpui_core::theme::{harness_mark, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, Named as _, Status, fold_icon, host_chip, inline_pill, project_mark,
    status_label, status_mark, tinted_icon, unread_dot, words,
};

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
        let key = thread.row.key();
        let row_key = self.table.row_key_for(thread.row.host_id, id);
        let look = self.row_look(&row_key, layout, window, cx);
        let palette = look.palette;
        let dragged = self.board.destination(thread).map(|to| DraggedCard {
            thread_id: row_key.clone(),
            title: thread.title.clone(),
            to: self.board.lanes[to].key.clone(),
            palette,
        });
        let open_key = row_key.clone();
        let details = self.details.get(&key);
        let update = thread.latest_update(self.state.read(cx), details);
        let expanded = self.expanded.contains(&key);
        let sides = &thread.row.side_chats;
        let shown = if expanded { sides.as_slice() } else { &[] };
        div()
            .pb(px(12.0))
            .child(
                v_flex()
                    .named(format!("thread-card-{row_key}"))
                    .role(Role::ListBoxOption)
                    .aria_label(thread.spoken_title.clone())
                    .aria_selected(look.selected)
                    .when(look.focused, |card| card.aria_active_descendant())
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
                    .group(row_group(&row_key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.click_item(&open_key, window, cx);
                    }))
                    .map(|row| Self::with_menu(row, &row_key, cx))
                    .when_some(dragged, |card, dragged| {
                        card.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    })
                    .child(self.render_card_place(thread, &row_key, &look, cx))
                    .child(
                        words(15.0, palette.text_primary, thread.title.clone())
                            .mt(px(8.0))
                            .line_clamp(2)
                            .text_ellipsis()
                            .line_height(ui_px(21.0))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .when(!update.is_empty(), |card| {
                        card.child(
                            words(13.0, palette.text_secondary, update)
                                .mt(px(5.0))
                                .line_clamp(2)
                                .text_ellipsis()
                                .line_height(ui_px(19.0)),
                        )
                    })
                    .children(self.render_card_actions(
                        thread,
                        &key,
                        &row_key,
                        sides.len(),
                        &look,
                        cx,
                    ))
                    .children(shown.iter().enumerate().map(|(line, side)| {
                        self.render_card_side_thread(&key, side, line + 1 == shown.len(), &look, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_card_place(
        &self,
        thread: &TableThread,
        row_key: &str,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = look.palette;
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
            (Grouping::Project, Some(status)) => details
                .shows(status)
                .then(|| status_label(status, &palette)),
            (Grouping::Project, None) => {
                (details.status).then(|| div().child(thread.words_without_status))
            }
        };
        let show_host = details.computer && self.board.grouping != Grouping::Host;
        let dot = first.is_some() && show_host;
        h_flex()
            .h(px(24.0))
            .gap(px(6.0))
            .items_center()
            .text_size(ui_px(12.0))
            .text_color(palette.text_muted)
            .children(first)
            .when(dot, |place| place.child("·"))
            .when(show_host, |place| {
                place.child(render_card_host_meta(
                    thread.row.host_id,
                    thread.host_name.clone(),
                    thread.offline_cached,
                    &palette,
                ))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .when(look.selected || !show_host, |room| room.min_w(px(24.0)))
                    .h_full()
                    .child(
                        render_peek_button(row_key, look, cx)
                            .absolute()
                            .right_0()
                            .size(px(24.0))
                            .when(!look.selected, |button| {
                                button
                                    .bg(palette.row_hover)
                                    .invisible()
                                    .group_hover(row_group(row_key), |style| style.visible())
                            }),
                    ),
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
                    .age(thread.row.settled_at, look.now_ms)
                    .map(|age| div().flex_shrink_0().text_size(ui_px(11.5)).child(age)),
            )
            .child(self.more_button(row_key, cx).size(px(24.0)))
            .into_any_element()
    }

    fn render_card_actions(
        &self,
        thread: &TableThread,
        key: &sage_gpui_core::state::ThreadKey,
        row_key: &str,
        side_count: usize,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let palette = look.palette;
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
        if action.is_none() && side_count == 0 && !failed {
            return None;
        }
        let asks = thread.status == Some(Status::NeedsInput);
        let row = h_flex()
            .mt(px(11.0))
            .h(px(26.0))
            .items_center()
            .justify_between()
            .child(self.render_side_count(key, row_key, side_count, look, cx))
            .when(failed, |row| {
                row.child(status_label(Status::Failed, &palette))
            })
            .children(action.map(|(label, icon, text, background)| {
                let open_key = row_key.to_owned();
                card_button(&format!("thread-answer-{row_key}"), look)
                    .aria_label(label)
                    .bg(background)
                    .text_color(text)
                    .hover(|style| style.opacity(0.85))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if asks {
                            this.show_in_peek(&open_key, window, cx);
                        } else {
                            this.activate(&open_key, cx);
                        }
                    }))
                    .child(label)
                    .children(icon)
            }));
        Some(row.into_any_element())
    }

    fn render_side_count(
        &self,
        key: &sage_gpui_core::state::ThreadKey,
        row_key: &str,
        count: usize,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        if count == 0 {
            return div().into_any_element();
        }
        let palette = look.palette;
        let expanded = self.expanded.contains(key);
        let target = key.clone();
        let label = match count {
            1 => "1 side thread".to_owned(),
            count => format!("{count} side threads"),
        };
        card_button(&format!("thread-expand-{row_key}"), look)
            .aria_label(label.clone())
            .aria_expanded(expanded)
            .ml(px(-6.0))
            .px(px(5.0))
            .gap(px(7.0))
            .text_size(ui_px(12.5))
            .text_color(palette.text_body)
            .hover(move |style| style.bg(palette.fill_soft))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_expanded(target.clone(), !expanded, cx);
            }))
            .child(tinted_icon(fold_icon(expanded), 13.0, palette.text_muted))
            .child(label)
            .into_any_element()
    }

    fn render_card_side_thread(
        &self,
        key: &sage_gpui_core::state::ThreadKey,
        side: &SideChat,
        last: bool,
        look: &RowLook,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let palette = look.palette;
        let title: SharedString = state.shown_chat_title(&side.chat_id).into();
        let host_name: SharedString = state.host_display_name(&side.host_id).into();
        let status = state.side_chat_status(side.host_id, side);
        let (target, chat_id) = (key.clone(), side.chat_id.clone());
        h_flex()
            .named(format!("card-side-thread-{chat_id}"))
            .role(Role::Button)
            .aria_label(title.clone())
            .relative()
            .h(px(32.0))
            .pl(px(23.0))
            .pr(px(6.0))
            .gap(px(8.0))
            .items_center()
            .rounded(px(6.0))
            .keyboard_outline(&palette)
            .when(look.selected, |row| row.tab_index(0))
            .hover(move |style| style.bg(palette.fill_soft))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_card_side_thread(&target, &chat_id, cx);
            }))
            .child(tree_connector(5.5, 16.0, 6.0, 17.0, last, palette))
            .children(status.map(|status| status_mark(status, &palette)))
            .child(
                words(12.5, palette.text_body, title)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when(look.details.computer, |row| {
                row.child(host_chip(
                    side.host_id,
                    host_name,
                    12.0,
                    11.5,
                    Some(110.0),
                    palette,
                ))
            })
            .into_any_element()
    }

    fn open_card_side_thread(
        &self,
        key: &sage_gpui_core::state::ThreadKey,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let side = self
            .table
            .thread_index_of(key)
            .map(|idx| &self.table.threads[idx])
            .and_then(|thread| {
                thread
                    .row
                    .side_chats
                    .iter()
                    .find(|side| side.chat_id == chat_id)
            });
        if let Some(side) = side {
            open_side_thread(self, side, cx);
        }
    }
}

fn card_button(id: &str, look: &RowLook) -> Stateful<Div> {
    inline_pill()
        .named(id.to_owned())
        .role(Role::Button)
        .keyboard_outline(&look.palette)
        .when(look.selected, |button| button.tab_index(0))
}
