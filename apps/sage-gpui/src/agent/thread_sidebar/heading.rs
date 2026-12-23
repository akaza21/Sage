use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use super::ThreadSidebar;
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds,
};
use crate::surface::{PageMenu, THREAD_MENU_SIZE, thread_menu};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{Labeled as _, quiet_button, status_label};

const MENU_ID: &str = "thread-heading-menu";

impl ThreadSidebar {
    fn toggle_menu(&mut self, anchor: PopoverAnchor, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.thread.is_none() {
            return;
        }
        let was_open = self.menu.is_some();
        let opens = PopoverDismissRegistry::should_open_on_toggle(MENU_ID, was_open, window, cx);
        self.menu = opens.then_some(anchor);
        if opens {
            window.prevent_default();
            window.focus(&self.menu_focus, cx);
        }
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.menu.take().is_some();
        if was_open {
            self.refocus = true;
            PopoverDismissRegistry::unregister(MENU_ID, cx);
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
        let (thread, anchor) = (self.shown.thread.as_ref()?, self.menu?);
        let close = Self::close_menu;
        let content = thread_menu(thread, &self.state, &self.menu_focus, close, palette, cx);
        PageMenu {
            id: MENU_ID.to_owned(),
            anchor,
            width: THREAD_MENU_SIZE.0,
            height: THREAD_MENU_SIZE.1,
            page: &self.bounds,
            focus: &self.menu_focus,
            close,
        }
        .render(content, window, cx)
    }

    fn render_more_button(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement {
        let accent = palette.accent;
        quiet_button("thread-more", IconName::Ellipsis, "More", palette)
            .debug_selector(|| "thread-more".to_owned())
            .size(px(21.0))
            .track_focus(&self.more_focus)
            .border_1()
            .border_color(transparent_black())
            .when(self.menu.is_none(), |button| {
                button
                    .opacity(0.0)
                    .group_hover("thread-heading", |style| style.opacity(1.0))
            })
            .focus_visible(move |button| button.opacity(1.0).border_color(accent))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                let anchor = anchor_from_button_bounds(&BoundsCell::default(), event.position());
                this.toggle_menu(anchor, window, cx);
            }))
    }

    pub(super) fn render_heading(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = self.shown.title.clone();
        v_flex()
            .mx(px(13.0))
            .pt(px(17.0))
            .pb(px(16.0))
            .gap(px(4.0))
            .border_b_1()
            .border_color(palette.hairline)
            .group("thread-heading")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let at = event.position;
                    let anchor = PopoverAnchor::Cursor(f32::from(at.x), f32::from(at.y));
                    this.toggle_menu(anchor, window, cx);
                }),
            )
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
                            .when(self.menu.is_none(), |heading| {
                                heading.labeled(title.clone())
                            })
                            .child(title),
                    )
                    .children(
                        self.shown
                            .thread
                            .as_ref()
                            .map(|_| self.render_more_button(palette, cx)),
                    ),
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
