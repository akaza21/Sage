//! Boxes that several parts of a chat share.

use gpui::{AnyElement, Div, IntoElement as _, ParentElement as _, Styled as _, div, px};
use gpui_component::v_flex;

use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) fn subcard_box(palette: &SagePalette) -> Div {
    v_flex()
        .rounded(px(12.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
}

pub(super) fn render_info_pill(text: String, palette: &SagePalette) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .text_size(ui_px(12.0))
        .text_color(palette.text_secondary)
        .child(text)
        .into_any_element()
}
