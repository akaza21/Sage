//! Metric tiles, utilization bars, accent swatch buttons, and byte formatting helpers.

use gpui::{
    App, ClickEvent, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative, rgb,
};
use gpui_component::{Icon, IconName, StyledExt as _};

use super::ui::subcard;
use crate::theme::{AccentSwatch, SagePalette, parse_hex_rgb};

pub(super) fn accent_swatch_dot(
    id_prefix: &'static str,
    swatch: AccentSwatch,
    selected: bool,
    size_px: f32,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hex = if palette.is_dark {
        swatch.dark_hex
    } else {
        swatch.light_hex
    };
    let color = rgb(parse_hex_rgb(hex).unwrap_or(0x3898EC));
    div()
        .id(SharedString::from(format!("{id_prefix}-{}", swatch.id)))
        .size(px(size_px))
        .rounded_full()
        .p(px(2.0))
        .border_2()
        .border_color(if selected {
            palette.text_primary
        } else {
            palette.subcard
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.border_color(palette.hairline_strong))
        .on_click(on_click)
        .child(
            div()
                .size_full()
                .rounded_full()
                .bg(color)
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px((size_px * 0.45).max(10.0)))
                            .text_color(palette.text_inverse),
                    )
                }),
        )
}

pub(super) fn metric_tile(
    label: &'static str,
    value: String,
    caption: String,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    subcard(palette)
        .flex_1()
        .min_w(px(140.0))
        .gap_1()
        .child(div().text_xs().text_color(palette.text_muted).child(label))
        .child(
            div()
                .text_base()
                .font_semibold()
                .font_family(mono.clone())
                .text_color(palette.text_primary)
                .child(value),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .truncate()
                .child(caption),
        )
}

pub(super) fn utilization_bar(ratio: f32, color: Hsla, palette: SagePalette) -> Div {
    div()
        .h(px(5.0))
        .w_full()
        .rounded_full()
        .bg(palette.row_selected)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(relative(ratio.clamp(0.0, 1.0))),
        )
}

pub(super) fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}
