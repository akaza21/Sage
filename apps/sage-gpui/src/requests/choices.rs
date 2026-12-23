use gpui::{
    Div, InteractiveElement as _, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};

use super::{RequestCard, RequestChoice};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

pub(crate) fn request_text(card: &RequestCard, question_px: f32, palette: &SagePalette) -> Div {
    v_flex()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(question_px))
                .line_height(px(question_px + 7.0))
                .font_medium()
                .text_color(palette.text_primary)
                .child(card.question.clone()),
        )
        .when(!card.context.is_empty(), |text| {
            text.child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_color(palette.text_secondary)
                    .when(card.context_is_code, |context| {
                        context.font_family(MONO_FONT_FAMILY).text_size(px(12.0))
                    })
                    .child(card.context.clone()),
            )
        })
}

pub(crate) fn choice_row(
    id: &'static str,
    index: usize,
    card: &RequestCard,
    picked: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let choice = &card.choices[index];
    let primary = index == 0 && card.suggests_first;
    let key_border = if primary {
        palette.text_inverse.opacity(0.25)
    } else {
        palette.hairline_strong
    };
    choice_surface(h_flex().id((id, index)), choice, primary, palette)
        .debug_selector(move || format!("{id}-{index}"))
        .w_full()
        .min_h(px(34.0))
        .py(px(6.0))
        .flex_shrink_0()
        .pl(px(12.0))
        .pr(px(10.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .text_size(px(13.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(choice.label.clone())
                .when(!choice.detail.is_empty(), |text| {
                    let detail = div().text_size(px(12.0)).opacity(0.7);
                    text.child(detail.child(choice.detail.clone()))
                }),
        )
        .map(|button| match index {
            _ if picked => button.child(tick(primary, palette)),
            0..=8 => button.child(
                h_flex()
                    .justify_center()
                    .flex_shrink_0()
                    .min_w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(key_border)
                    .text_size(px(11.0))
                    .child((index + 1).to_string()),
            ),
            _ => button,
        })
}

pub(crate) fn choice_surface(
    button: Stateful<Div>,
    choice: &RequestChoice,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (fill, text, border) = if primary {
        (
            palette.text_primary,
            palette.text_inverse,
            palette.text_primary,
        )
    } else {
        (
            palette.row_selected,
            palette.text_primary,
            palette.hairline_strong,
        )
    };
    let focus = palette.accent;
    button
        .border_1()
        .border_color(border)
        .bg(fill)
        .text_color(text)
        .font_medium()
        .cursor_pointer()
        .hover(move |button| button.bg(fill.opacity(0.88)))
        .tab_index(0)
        .focus_visible(move |button| button.border_color(focus))
        .role(Role::Button)
        .aria_label(choice.label.clone())
}

pub(crate) fn tick(on_light: bool, palette: &SagePalette) -> Icon {
    let color = if on_light {
        palette.text_inverse
    } else {
        palette.success
    };
    Icon::new(IconName::Check)
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(color)
}
