use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ThreadSidebar;
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds,
};
use crate::surface::{PageMenu, THREAD_MENU_SIZE, thread_menu};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{Labeled as _, quiet_button, status_label};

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
        let side_threads = self.shown.side_chats.iter();
        let mut threads = side_threads
            .filter_map(|chat| chat.thread.as_ref())
            .chain(&self.shown.thread);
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
        PageMenu {
            id: menu_id(&self.menu_chat_id),
            anchor,
            width: THREAD_MENU_SIZE.0,
            height: THREAD_MENU_SIZE.1,
            page: &self.bounds,
            focus: &self.menu_focus,
            close,
        }
        .render(content, window, cx)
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
        quiet_button(id.clone(), IconName::Ellipsis, "More", palette)
            .debug_selector(move || id.to_string())
            .size(px(21.0))
            .tab_index(0)
            .when(self.menu_chat_id == chat_id, |button| {
                button.track_focus(&self.more_focus)
            })
            .border_1()
            .border_color(transparent_black())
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
        let title = self.shown.title.clone();
        let thread = self.shown.thread.as_ref();
        let thread_id = thread.map(|thread| thread.thread_id.as_str());
        v_flex()
            .mx(px(13.0))
            .pt(px(17.0))
            .pb(px(16.0))
            .gap(px(4.0))
            .border_b_1()
            .border_color(palette.hairline)
            .group("thread-heading")
            .when_some(thread_id, |heading, id| {
                Self::open_menu_on_right_click(heading, id.to_owned(), cx)
            })
            .child(
                h_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("thread-heading")
                            .debug_selector(|| "thread-heading".to_owned())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.0))
                            .line_height(px(21.0))
                            .font_semibold()
                            .text_color(palette.text_primary)
                            .aria_label(title.clone())
                            .when(!thread_id.is_some_and(|id| self.has_menu(id)), |heading| {
                                heading.labeled(title.clone())
                            })
                            .child(title),
                    )
                    .children(thread_id.map(|id| {
                        let group = "thread-heading".into();
                        self.render_more_button("thread-more".into(), id, group, palette, cx)
                    })),
            )
            .child(
                h_flex()
                    .gap(px(7.0))
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .map(|row| match self.shown.status {
                        Some(status) => {
                            row.child(status_label("open-thread-status", status, palette))
                        }
                        None => row.child("Not started"),
                    })
                    .child("·")
                    .child(
                        Icon::new(if self.shown.host_id.is_local() {
                            AssetIcon::Laptop
                        } else {
                            AssetIcon::Cpu
                        })
                        .size(px(12.0))
                        .flex_shrink_0(),
                    )
                    .child(div().size(px(5.0)).rounded(px(2.5)).flex_shrink_0().bg(
                        if self.shown.host_connected {
                            palette.success
                        } else {
                            palette.text_dim
                        },
                    ))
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
