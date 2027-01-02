use gpui::{Div, IntoElement, Styled as _};
use gpui_component::StyledExt as _;

use super::words;
use crate::theme::{SagePalette, ui_px};

pub fn section_heading(title: impl IntoElement, palette: &SagePalette) -> Div {
    words(15.0, palette.text_primary, title)
        .line_height(ui_px(22.0))
        .font_semibold()
}
