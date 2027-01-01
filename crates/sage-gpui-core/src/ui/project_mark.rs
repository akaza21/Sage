use gpui::{Div, FontWeight, Hsla, Pixels, SharedString, Styled as _, div, prelude::*, px};

use crate::theme::SagePalette;

pub fn project_letter_and_color(name: &str, palette: &SagePalette) -> (SharedString, Hsla) {
    let letter = name.chars().find(|c| c.is_alphanumeric());
    let letter = letter.map_or_else(|| "#".to_owned(), |c| c.to_uppercase().collect());
    let sum = name.bytes().fold(0u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let colors = palette.project_marks;
    (letter.into(), colors[sum as usize % colors.len()])
}

pub fn project_mark(name: &str, size: Pixels, palette: &SagePalette) -> Div {
    let (letter, color) = project_letter_and_color(name, palette);
    div()
        .size(size)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded((size * 0.28).round())
        .bg(palette.fill_soft)
        .text_size((size * 0.45).max(px(11.0)))
        .line_height(size)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(letter)
}
