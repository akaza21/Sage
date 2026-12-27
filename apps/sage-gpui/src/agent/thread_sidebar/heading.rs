use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ThreadSidebar;
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds,
};
use crate::surface::{MENU_W, PageMenu, thread_menu};
use crate::theme::{SagePalette, harness_mark, ui_px};
use crate::ui::{KeyboardStop as _, menu_width, quiet_button, status_label, unread_dot, words};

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

    pub(super) fn render_menu(
        &self,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor = self.menu?;
        let mut threads = std::iter::once(&self.shown.main_chat)
            .chain(&self.shown.side_chats)
            .filter_map(|chat| chat.thread.as_ref());
        let thread = threads.find(|thread| thread.thread_id == self.menu_chat_id)?;
        let close = Self::close_menu;
        let content = thread_menu(
            thread,
            &self.state,
            &self.menu_focus,
            close,
            None,
            palette,
            cx,
        );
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
        let show_host =
            !self.state.read(cx).hosts.records.is_empty() || self.shown.host_id.is_remote();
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
                        Some(status) => {
                            row.child(status_label("open-thread-status", status, palette))
                        }
                        None => row.child(self.shown.words_without_status),
                    })
                    .child("·")
                    .when(show_host, |row| {
                        row.child(
                            Icon::new(if self.shown.host_id.is_local() {
                                AssetIcon::Laptop
                            } else {
                                AssetIcon::Cpu
                            })
                            .size(px(12.0))
                            .flex_shrink_0(),
                        )
                        .child(
                            div().size(px(5.0)).rounded(px(2.5)).flex_shrink_0().bg(
                                if self.shown.host_connected {
                                    palette.success
                                } else {
                                    palette.text_dim
                                },
                            ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.shown.computer.clone()),
                    )
                    .children(
                        self.shown
                            .mark
                            .as_ref()
                            .map(|mark| harness_mark(mark, 14.0, palette)),
                    ),
            )
    }
}
