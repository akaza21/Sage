use gpui::{Div, IntoElement, Styled as _, px};
use gpui_component::StyledExt as _;

use super::words;
use crate::theme::SagePalette;

pub fn section_heading(title: impl IntoElement, palette: &SagePalette) -> Div {
    words(15.0, palette.text_primary, title)
        .line_height(px(22.0))
        .font_semibold()
}
