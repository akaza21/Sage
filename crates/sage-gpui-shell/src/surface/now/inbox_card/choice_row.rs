use gpui::{
    AnyElement, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use sage_gpui_chat::requests::choice_colors;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::tinted_icon;

pub(super) fn choice_row(
    id: String,
    label: SharedString,
    detail: SharedString,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let selector = id.clone();
    let (fill, text, border) = choice_colors(primary, palette);
    let (hover, focus) = (palette.fill_active, palette.accent);
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .min_h(px(34.0))
        .flex_shrink_0()
        .py(px(5.0))
        .pl(px(12.0))
        .pr(px(10.0))
        .gap(px(10.0))
        .items_center()
        .rounded(px(8.0))
        .bg(fill)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(focus))
        .map(|row| {
            if primary {
                row.hover(|s| s.opacity(0.92))
            } else {
                row.hover(move |s| s.bg(hover))
            }
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .text_size(ui_px(13.0))
                .text_color(text)
                .child(div().whitespace_normal().font_medium().child(label))
                .when(!detail.is_empty(), |column| {
                    column.child(
                        div()
                            .whitespace_normal()
                            .text_size(ui_px(12.0))
                            .opacity(0.65)
                            .child(detail),
                    )
                }),
        )
}

pub(super) fn key_badge(number: usize, primary: bool, palette: &SagePalette) -> AnyElement {
    let color = if primary {
        palette.text_inverse
    } else {
        palette.text_secondary
    };
    h_flex()
        .size(px(18.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(color.opacity(0.35))
        .text_size(ui_px(11.0))
        .text_color(color)
        .child(number.to_string())
        .into_any_element()
}

pub(super) fn tick(color: Hsla) -> AnyElement {
    tinted_icon(IconName::Check, 14.0, color)
        .flex_shrink_0()
        .into_any_element()
}

pub(super) fn reply_pill(palette: &SagePalette) -> Div {
    h_flex()
        .h(px(34.0))
        .flex_shrink_0()
        .px(px(8.0))
        .items_center()
        .rounded(px(17.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(ui_px(13.0))
}
