//! Metric tiles, utilization bars, and byte formatting helpers for `SettingsView`.

use gpui::{Div, Hsla, ParentElement, SharedString, Styled, div, px, relative};
use gpui_component::{StyledExt as _, v_flex};

use crate::theme::{SagePalette, density_px};

/// Subtle elevated charcoal surface for Linear multi-row cards on dark canvases,
/// and clean tinted paper surface on light canvases.
pub(super) fn card_surface(palette: SagePalette) -> Hsla {
    if palette.is_dark {
        palette.raised
    } else {
        palette.subcard
    }
}

/// Unified zero-padding multi-row Linear card (`rounded(10)`, single hairline, elevated surface).
pub(crate) fn linear_card(palette: SagePalette) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(10.0))
        .bg(card_surface(palette))
        .border_1()
        .border_color(palette.hairline)
        .overflow_hidden()
}

/// Padded single-block card for metric tiles or compact standalone blocks.
pub(super) fn subcard(palette: SagePalette) -> Div {
    let pad = density_px(12.0, 16.0, 18.0);
    linear_card(palette).p(px(pad))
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
        .min_w(px(148.0))
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.5))
                .font_medium()
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(22.0))
                .font_semibold()
                .font_family(mono.clone())
                .text_color(palette.text_primary)
                .child(value),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .truncate()
                .child(caption),
        )
}

pub(super) fn utilization_bar(ratio: f32, color: Hsla, palette: SagePalette) -> Div {
    div()
        .h(px(4.0))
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
