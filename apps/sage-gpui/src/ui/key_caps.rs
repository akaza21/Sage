use gpui::{Div, ParentElement as _, Styled as _, px};
use gpui_component::h_flex;

use crate::theme::SagePalette;

/// One cap for each key of `keys`, which is written like `Ctrl+Shift+P`.
pub fn key_caps(keys: &str, palette: SagePalette) -> Div {
    let plus = keys.ends_with('+').then_some("+");
    let names = keys.split('+').filter(|key| !key.is_empty());
    h_flex()
        .flex_shrink_0()
        .gap(px(4.0))
        .children(names.chain(plus).map(|key| {
            h_flex()
                .h(px(18.0))
                .px(px(5.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(palette.hairline_strong)
                .bg(palette.surface_elevated)
                .text_size(px(11.0))
                .text_color(palette.text_secondary)
                .child(key.to_owned())
        }))
}
