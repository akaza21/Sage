use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};

use super::words;
use crate::shell_shared::keybindings::DismissOverlay;
use crate::theme::{SagePalette, ui_px};

pub fn modal_card(width: f32, palette: &SagePalette) -> Div {
    v_flex()
        .w(px(width))
        .rounded(px(14.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

type DialogAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Primary,
    Plain,
    Danger,
}

pub struct DialogButton {
    id: &'static str,
    label: SharedString,
    tone: ButtonTone,
    on_click: DialogAction,
}

#[derive(IntoElement)]
pub struct Dialog {
    pub id: &'static str,
    pub title: SharedString,
    pub detail: SharedString,
    pub icon: Icon,
    pub buttons: Vec<DialogButton>,
    pub focus: FocusHandle,
    pub palette: SagePalette,
}

impl Dialog {
    pub fn button(
        mut self,
        id: &'static str,
        label: impl Into<SharedString>,
        tone: ButtonTone,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.buttons.push(DialogButton {
            id,
            label: label.into(),
            tone,
            on_click: Rc::new(on_click),
        });
        self
    }
}

fn render_button(button: DialogButton, p: SagePalette) -> impl IntoElement {
    let (bg, border, fg) = match button.tone {
        ButtonTone::Primary => (p.text_primary, p.text_primary, p.text_inverse),
        ButtonTone::Plain => (p.row_selected, p.hairline_strong, p.text_body),
        ButtonTone::Danger => (p.row_selected, p.danger.opacity(0.42), p.danger),
    };
    let on_click = button.on_click;
    h_flex()
        .id(button.id)
        .debug_selector(move || button.id.to_owned())
        .role(Role::Button)
        .aria_label(button.label.clone())
        .tab_index(0)
        .h(px(28.0))
        .px(px(10.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(7.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(fg)
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .focus_visible(move |s| s.border_color(p.accent))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(button.label)
}

impl RenderOnce for Dialog {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.card(None)
    }
}

impl Dialog {
    pub fn card(self, body: Option<AnyElement>) -> impl IntoElement {
        let palette = self.palette;
        let default_action = self
            .buttons
            .iter()
            .find(|b| b.tone == ButtonTone::Primary)
            .map(|b| b.on_click.clone());
        let focus = self.focus.clone();
        modal_card(500.0, &palette)
            .max_w(relative(0.94))
            .rounded(px(8.0))
            .pt(px(20.0))
            .pr(px(18.0))
            .pb(px(14.0))
            .pl(px(20.0))
            .id(self.id)
            .debug_selector(move || self.id.to_owned())
            .role(Role::AlertDialog)
            .aria_label(self.title.clone())
            .aria_description(self.detail.clone())
            .when_some(default_action, |card, action| {
                card.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "enter"
                        && !ev.keystroke.modifiers.modified()
                        && focus.is_focused(window)
                    {
                        cx.stop_propagation();
                        action(window, cx);
                    }
                })
            })
            .child(
                h_flex()
                    .items_start()
                    .gap(px(14.0))
                    .child(self.icon.size(px(30.0)).flex_shrink_0())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.0))
                            .child(
                                words(14.0, palette.text_primary, self.title)
                                    .line_height(ui_px(20.0))
                                    .font_medium(),
                            )
                            .child(
                                words(13.0, palette.text_secondary, self.detail)
                                    .id("dialog-detail")
                                    .max_h(px(260.0))
                                    .overflow_y_scroll()
                                    .line_height(ui_px(19.0)),
                            )
                            .children(body),
                    ),
            )
            .child(
                h_flex()
                    .mt(px(20.0))
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .children(
                        self.buttons
                            .into_iter()
                            .map(|button| render_button(button, palette)),
                    ),
            )
            .focus_trap("dialog-focus", &self.focus)
    }
}

pub fn dialog_over_window(
    dialog: Dialog,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (focus, palette) = (dialog.focus.clone(), dialog.palette);
    over_window(dialog, &focus, &focus, palette, on_cancel, window, cx)
}

pub fn over_window(
    card: impl IntoElement,
    focus: &FocusHandle,
    first: &FocusHandle,
    palette: SagePalette,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if !first.is_focused(window) && !focus.contains_focused(window, cx) {
        first.focus(window, cx);
    }
    let size = window.viewport_size();
    let cancel: DialogAction = Rc::new(on_cancel);
    let on_escape = cancel.clone();
    let backdrop = div()
        .id("dialog-backdrop")
        .w(size.width)
        .h(size.height)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(palette.dialog_shade())
        .on_mouse_down(MouseButton::Left, move |press, window, cx| {
            if press.click_count < 2 {
                cancel(window, cx);
            }
        })
        .on_action(move |_: &DismissOverlay, window, cx| on_escape(window, cx))
        .child(card);
    deferred(anchored().position(point(px(0.0), px(0.0))).child(backdrop))
        .with_priority(4)
        .into_any_element()
}
