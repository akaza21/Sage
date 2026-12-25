//! What the sections of `Overview` are built from.

use gpui::{
    Div, FontWeight, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    Styled as _, div, px,
};
use gpui_component::{h_flex, v_flex};

use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

pub(super) fn count_pill(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .px(px(6.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline)
        .flex()
        .items_center()
        .text_size(px(10.5))
        .text_color(palette.text_muted)
        .child(text.into())
}

pub(super) fn section_title(title: &'static str, palette: SagePalette) -> Div {
    div()
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_muted)
        .child(title)
}

pub(super) fn counted_section(title: &'static str, count: usize, palette: SagePalette) -> Div {
    v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .child(section_title(title, palette))
                .child(count_pill(count.to_string(), palette)),
        )
}

pub(super) fn link_row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    height: f32,
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id.into())
        .h(px(height))
        .px(px(8.0))
        .gap(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |row| row.bg(palette.row_hover))
        .button_stop(name, &palette)
}

pub(super) fn row_label(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(12.0))
        .text_color(palette.text_body)
        .child(text.into())
}

pub(super) fn small_button(
    id: impl Into<SharedString>,
    label: &'static str,
    name: impl Into<SharedString>,
    palette: SagePalette,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(px(19.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |button| button.bg(palette.row_hover))
        .button_stop(name, &palette)
        .text_size(px(10.5))
        .text_color(palette.text_muted)
        .child(label)
}
