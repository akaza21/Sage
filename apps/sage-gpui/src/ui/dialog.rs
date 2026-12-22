use std::rc::Rc;

use gpui::{
    App, Div, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};

use crate::theme::SagePalette;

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

struct DialogButton {
    id: &'static str,
    label: SharedString,
    tone: ButtonTone,
    on_click: DialogAction,
}

#[derive(IntoElement)]
pub struct Dialog {
    id: &'static str,
    title: SharedString,
    detail: SharedString,
    icon: Icon,
    buttons: Vec<DialogButton>,
    focus: FocusHandle,
    palette: SagePalette,
}

impl Dialog {
    pub fn new(
        id: &'static str,
        icon: impl Into<Icon>,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        focus: FocusHandle,
        palette: SagePalette,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            detail: detail.into(),
            icon: icon.into(),
            buttons: Vec::new(),
            focus,
            palette,
        }
    }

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
        .text_size(px(12.0))
        .font_medium()
        .text_color(fg)
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .focus_visible(move |s| s.border_color(p.accent))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(button.label)
}

impl RenderOnce for Dialog {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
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
                                div()
                                    .text_size(px(14.0))
                                    .line_height(px(20.0))
                                    .font_medium()
                                    .text_color(palette.text_primary)
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .line_height(px(19.0))
                                    .text_color(palette.text_secondary)
                                    .child(self.detail),
                            ),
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
