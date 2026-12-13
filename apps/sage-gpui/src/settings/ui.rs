//! Shared Linear-grade card, header, row, and search layout primitives for `SettingsView`.

use gpui::{
    Div, Entity, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

pub(super) use super::ui_controls::{
    action_button, chevron_button, icon_action_button, meta_kv, segment_pill, segmented_bar,
    status_badge, subtle_action_button, switch_control,
};
pub(super) use super::ui_metrics::{format_mb, metric_tile, utilization_bar};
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

/// Page-level title (`22px` SemiBold) + `13px` muted subtitle with generous bottom rhythm.
pub(super) fn section_header(
    title: &'static str,
    subtitle: &'static str,
    palette: SagePalette,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(5.0))
        .pb(px(4.0))
        .child(
            div()
                .text_size(px(22.0))
                .line_height(px(28.0))
                .font_semibold()
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(19.0))
                .text_color(palette.text_muted)
                .child(subtitle),
        )
}

/// Wrapping page header with right-aligned action controls that never clip at narrow widths.
pub(super) fn page_header_with_actions(
    title: &'static str,
    subtitle: &'static str,
    palette: SagePalette,
    actions: impl IntoElement,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_start()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .pb(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w(px(220.0))
                .child(section_header(title, subtitle, palette).pb(px(0.0))),
        )
        .child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .flex_shrink_0()
                .max_w_full()
                .pt(px(2.0))
                .child(actions),
        )
}

/// Clean Title Case subsection heading (`14px` Medium) + optional `12px` muted subtitle,
/// placed OUTSIDE and ABOVE each grouped Linear card.
pub(super) fn subsection_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    palette: SagePalette,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_medium()
                .text_color(palette.text_primary)
                .child(title.into()),
        )
        .when_some(subtitle, |col, sub| {
            col.child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(palette.text_muted)
                    .child(sub),
            )
        })
}

/// Subsection heading outside a card with right-aligned count badge or action control.
pub(super) fn subsection_header_with_right(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: impl IntoElement,
    palette: SagePalette,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap_x_3()
        .gap_y_1p5()
        .child(
            div()
                .flex_1()
                .min_w(px(180.0))
                .child(subsection_header(title, subtitle, palette)),
        )
        .child(div().flex_shrink_0().child(right))
}

/// Pairs an external Title Case subsection heading with its unified Linear card.
pub(super) fn card_section(
    title: impl Into<SharedString>,
    subtitle: Option<&'static str>,
    card: impl IntoElement,
    palette: SagePalette,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header(
            title,
            subtitle.map(SharedString::from),
            palette,
        ))
        .child(card)
}

/// Unified zero-padding multi-row Linear card (`rounded(10)`, single hairline, elevated surface).
pub(super) fn linear_card(palette: SagePalette) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(10.0))
        .bg(card_surface(palette))
        .border_1()
        .border_color(palette.hairline)
        .overflow_hidden()
}

/// Standard padded row container inside a `linear_card` (`px(16)` / `py(13)` at default density).
pub(super) fn card_row() -> Div {
    let py = density_px(10.0, 13.0, 15.0);
    v_flex().w_full().min_w_0().px(px(16.0)).py(px(py))
}

/// Padded single-block card for metric tiles or compact standalone blocks.
pub(super) fn subcard(palette: SagePalette) -> Div {
    let pad = density_px(12.0, 16.0, 18.0);
    linear_card(palette).p(px(pad))
}

pub(super) fn divider(palette: SagePalette) -> Div {
    div().h(px(1.0)).w_full().bg(palette.hairline)
}

/// Standard Linear setting row (`13px` Medium title, `12px` muted description, right-aligned control).
pub(super) fn setting_row(
    label: &'static str,
    description: &'static str,
    palette: SagePalette,
    control: impl IntoElement,
) -> Div {
    let py = density_px(10.0, 13.0, 15.0);
    h_flex()
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .py(px(py))
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(200.0))
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(palette.text_muted)
                        .child(description),
                ),
        )
        .child(div().flex_shrink_0().max_w_full().child(control))
}

/// Clean dark `Search...` input (`32px` height, subtle fill, single hairline).
pub(super) fn search_box(input: &Entity<InputState>, palette: SagePalette) -> Div {
    h_flex()
        .h(px(32.0))
        .px(px(10.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(7.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            Icon::new(IconName::Search)
                .size(px(13.5))
                .text_color(palette.text_muted),
        )
        .child(
            div().flex_1().min_w_0().text_size(px(12.5)).child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(true),
            ),
        )
}
