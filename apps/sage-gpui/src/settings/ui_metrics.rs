//! Metric tiles, utilization bars, and byte formatting helpers for `SettingsView`.

use gpui::{Div, Hsla, ParentElement, Pixels, SharedString, Styled, div, px, relative};
use gpui_component::{StyledExt as _, h_flex, v_flex};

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

pub(super) fn metric_tiles(
    tiles: [(&'static str, String, String); 3],
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let tiles = tiles.map(|(label, value, caption)| {
        linear_card(palette)
            .p(px(density_px(12.0, 16.0, 18.0)))
            .flex_1()
            .min_w(px(148.0))
            .gap(px(4.0))
            .child(muted_text(px(11.5), label, palette).font_medium())
            .child(
                row_title(value, palette)
                    .text_size(px(18.0))
                    .line_height(px(22.0))
                    .font_semibold()
                    .font_family(mono.clone()),
            )
            .child(muted_text(px(11.5), caption, palette).truncate())
    });
    h_flex().flex_wrap().gap(px(10.0)).children(tiles)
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

pub(crate) fn row_title(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .text_size(px(13.0))
        .font_medium()
        .text_color(palette.text_primary)
        .child(text.into())
}

pub(crate) fn muted_text(
    size: impl Into<Pixels>,
    text: impl Into<SharedString>,
    palette: SagePalette,
) -> Div {
    div()
        .text_size(size.into())
        .text_color(palette.text_muted)
        .child(text.into())
}
