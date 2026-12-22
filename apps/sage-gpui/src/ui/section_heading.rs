use gpui::{Div, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::StyledExt as _;

use crate::theme::SagePalette;

pub fn section_heading(title: impl Into<SharedString>, palette: &SagePalette) -> Div {
    div()
        .text_size(px(15.0))
        .line_height(px(22.0))
        .font_semibold()
        .text_color(palette.text_primary)
        .child(title.into())
}
