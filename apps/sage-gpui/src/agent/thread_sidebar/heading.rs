use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::{ChatRow, ThreadSidebar};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds, popover_surface,
};
use crate::surface::{MENU_W, PageMenu, thread_menu};
use crate::theme::{SagePalette, harness_mark, ui_px};
use crate::ui::{
    ComputerStatus, KeyboardStop as _, MenuRow, host_icon_for, menu_caption, menu_width,
    quiet_button, status_label, status_mark, unread_dot, words,
};

const NEW_SIDE_HOST_MENU: &str = "__new_side_host__";

fn menu_id(chat_id: &str) -> String {
    format!("thread-sidebar-menu-{chat_id}")
}

impl ThreadSidebar {
    fn toggle_menu(
        &mut self,
        chat_id: &str,
        anchor: PopoverAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_open = self.has_menu(chat_id);
        let id = menu_id(chat_id);
        let opens = PopoverDismissRegistry::should_open_on_toggle(&id, was_open, window, cx);
        self.menu = opens.then_some(anchor);
        if opens {
            chat_id.clone_into(&mut self.menu_chat_id);
            window.prevent_default();
            window.focus(&self.menu_focus, cx);
        }
        cx.notify();
    }

    pub(super) fn has_menu(&self, chat_id: &str) -> bool {
        self.menu.is_some() && self.menu_chat_id == chat_id
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.menu.take().is_some();
        if was_open {
            self.refocus = true;
            PopoverDismissRegistry::unregister(&menu_id(&self.menu_chat_id), cx);
            cx.notify();
        }
        was_open
    }

    pub(super) fn render_new_side_host_button(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        quiet_button(
            "new-side-thread-host",
            IconName::ChevronDown,
            "New side thread on host",
            palette,
        )
        .tab_index(0)
        .keyboard_outline(palette)
        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            let anchor = anchor_from_button_bounds(&BoundsCell::default(), event.position());
            this.toggle_menu(NEW_SIDE_HOST_MENU, anchor, window, cx);
        }))
    }

    pub(super) fn render_menu(
        &self,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor = self.menu?;
        let close = Self::close_menu;
        let content = if self.menu_chat_id == NEW_SIDE_HOST_MENU {
            let state = self.state.read(cx);
            let rows = state
                .all_known_hosts()
                .into_iter()
                .enumerate()
                .map(|(order, host_id)| {
                    let name = state.host_display_name(&host_id);
                    let status = ComputerStatus::of_host(state, &host_id, palette);
                    let label = if status.is_connected {
                        name
                    } else {
                        format!("{name} ({})", status.words)
                    };
                    let row = MenuRow::new(format!("side-thread-host-{host_id}"), label)
                        .icon(host_icon_for(&host_id))
                        .disabled(!status.is_connected);
                    if !status.is_connected {
                        return row.build(palette);
                    }
                    row.build_focusable(order, palette).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.side_threads_folded = false;
                            this.close_menu(cx);
                            this.state.update(cx, |s, cx| {
                                s.start_side_thread_on_host(host_id, cx);
                            });
                        },
                    ))
                });
            popover_surface(palette).w(px(menu_width(MENU_W))).child(
                v_flex()
                    .child(menu_caption("New side thread on", palette))
                    .children(rows),
            )
        } else {
            let mut threads = std::iter::once(&self.shown.main_chat)
                .chain(&self.shown.side_chats)
                .filter_map(|chat| chat.thread.as_ref());
            let thread = threads.find(|thread| thread.thread_id == self.menu_chat_id)?;
            thread_menu(
                thread,
                &self.state,
                &self.menu_focus,
                close,
                None,
                palette,
                cx,
            )
        };
        let menu = PageMenu {
            id: menu_id(&self.menu_chat_id),
            anchor,
            width: menu_width(MENU_W),
            focus: &self.menu_focus,
            close,
        };
        Some(menu.render(content, window, cx))
    }

    pub(super) fn open_menu_on_right_click<E: InteractiveElement>(
        row: E,
        chat_id: String,
        cx: &Context<Self>,
    ) -> E {
        let open = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            let at = event.position;
            let anchor = PopoverAnchor::Cursor(f32::from(at.x), f32::from(at.y));
            this.toggle_menu(&chat_id, anchor, window, cx);
        });
        row.on_mouse_down(MouseButton::Right, open)
    }

    pub(super) fn render_more_button(
        &self,
        id: SharedString,
        chat_id: &str,
        group: SharedString,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let accent = palette.accent;
        quiet_button(id, IconName::Ellipsis, "More", palette)
            .size(px(21.0))
            .tab_index(0)
            .when(self.menu_chat_id == chat_id, |button| {
                button.track_focus(&self.more_focus)
            })
            .keyboard_outline(palette)
            .when(!self.has_menu(chat_id), |button| {
                button
                    .opacity(0.0)
                    .group_hover(group, |style| style.opacity(1.0))
            })
            .focus_visible(move |button| button.opacity(1.0).border_color(accent))
            .on_click(cx.listener({
                let chat_id = chat_id.to_owned();
                move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let anchor =
                        anchor_from_button_bounds(&BoundsCell::default(), event.position());
                    this.toggle_menu(&chat_id, anchor, window, cx);
                }
            }))
    }

    pub(super) fn render_heading(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let chat = &self.shown.main_chat;
        let chat_id = chat.chat_id.as_deref().unwrap_or_default();
        let more = chat.thread.as_ref().map(|thread| {
            let group = "row-thread-heading".into();
            self.render_more_button("thread-more".into(), &thread.thread_id, group, palette, cx)
        });
        let is_remote = self.shown.host_id.is_remote();
        let show_host = is_remote || !self.state.read(cx).hosts.records.is_empty();
        let computer = || {
            let icon = Icon::new(host_icon_for(&self.shown.host_id)).size(px(12.0));
            let status = &self.shown.connection;
            let status = status.mark_with_words("open-thread-computer", 12.0, palette);
            h_flex()
                .min_w_0()
                .gap(px(7.0))
                .children(show_host.then(|| icon.flex_shrink_0()))
                .child(
                    words(12.0, palette.text_muted, self.shown.computer.clone())
                        .min_w_0()
                        .truncate(),
                )
                .children(show_host.then_some(status))
        };
        self.chat_row(chat, "thread-heading".to_owned(), palette, cx)
            .mt(px(8.0))
            .py(px(8.0))
            .flex_col()
            .items_stretch()
            .gap(px(4.0))
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(
                        words(14.0, palette.text_primary, chat.title.clone())
                            .min_w_0()
                            .truncate()
                            .line_height(ui_px(21.0))
                            .font_semibold(),
                    )
                    .children(unread_dot(chat_id, chat.unread, palette))
                    .child(div().flex_1())
                    .children(more),
            )
            .child(
                h_flex()
                    .gap(px(7.0))
                    .items_center()
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .map(|row| match self.shown.status {
                        Some(status) => row.child(status_label(status, palette)),
                        None => row.child(self.shown.words_without_status),
                    })
                    .map(|row| match is_remote {
                        true => row.child(div().flex_1()),
                        false => row.child("·").child(computer().flex_1()),
                    })
                    .children(
                        self.shown
                            .mark
                            .as_ref()
                            .map(|mark| harness_mark(mark, 14.0, palette)),
                    ),
            )
            .when(is_remote, |heading| heading.child(computer()))
    }

    pub(super) fn render_side_chat(
        &self,
        chat: &ChatRow,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let chat_id = chat.chat_id.as_deref().unwrap_or_default();
        let selector = format!("thread-chat-{chat_id}");
        let more = chat.thread.as_ref().map(|thread| {
            let id = format!("thread-more-{}", thread.thread_id).into();
            let group = format!("row-{selector}").into();
            self.render_more_button(id, &thread.thread_id, group, palette, cx)
        });
        let selected = self.shown.active_chat_id == chat.chat_id;
        let color = if selected {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        let row = self.chat_row(chat, selector, palette, cx);
        let diff_host = chat.host_id != self.shown.host_id;
        side_row(row, AssetIcon::CornerDownRight, color)
            .child(div().min_w_0().truncate().child(chat.title.clone()))
            .children(unread_dot(chat_id, chat.unread, palette))
            .child(div().flex_1())
            .when(diff_host, |row| {
                row.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(px(4.0))
                        .items_center()
                        .text_size(ui_px(11.0))
                        .text_color(palette.text_muted)
                        .child(Icon::new(host_icon_for(&chat.host_id)).size(px(11.0)))
                        .child(
                            div()
                                .max_w(px(72.0))
                                .truncate()
                                .child(chat.host_name.clone()),
                        ),
                )
            })
            .children(chat.ongoing.map(|status| status_mark(status, palette)))
            .children(more)
            .into_any_element()
    }
}

pub(super) fn side_row(row: Stateful<Div>, icon: impl Into<Icon>, color: Hsla) -> Stateful<Div> {
    row.h(px(36.0))
        .px(px(10.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .text_size(ui_px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon.into().size(px(15.0)).flex_shrink_0())
}
