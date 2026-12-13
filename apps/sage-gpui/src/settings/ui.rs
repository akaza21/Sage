//! Shared Linear / T3 Code / Sage design primitives for `SettingsView`.

use gpui::{
    App, ClickEvent, Div, Entity, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

pub(super) use super::ui_metrics::{format_mb, metric_tile, utilization_bar};
use crate::theme::{SagePalette, density_px};

pub(super) fn section_header(
    title: &'static str,
    subtitle: &'static str,
    palette: SagePalette,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(24.0))
                .font_semibold()
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(palette.text_muted)
                .child(subtitle),
        )
}

/// Wrapping section header with right-aligned action buttons that never clip at desktop or narrow widths.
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
        .child(
            div()
                .flex_1()
                .min_w(px(220.0))
                .child(section_header(title, subtitle, palette)),
        )
        .child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .flex_shrink_0()
                .max_w_full()
                .child(actions),
        )
}

pub(super) fn group_label(label: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .text_size(px(11.0))
        .font_semibold()
        .text_color(palette.text_muted)
        .child(label.into())
}

pub(super) fn subcard(palette: SagePalette) -> Div {
    let pad = density_px(10.0, 14.0, 16.0);
    v_flex()
        .w_full()
        .min_w_0()
        .p(px(pad))
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
}

pub(super) fn divider(palette: SagePalette) -> Div {
    div().h(px(1.0)).w_full().bg(palette.hairline)
}

pub(super) fn setting_row(
    label: &'static str,
    description: &'static str,
    palette: SagePalette,
    control: impl IntoElement,
) -> Div {
    let py = density_px(1.0, 2.0, 4.0);
    h_flex()
        .w_full()
        .min_w_0()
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
                        .text_size(px(13.5))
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

/// Comfortable single-border search input (`34px` height, `13px` text, `8px` radius).
pub(super) fn search_box(input: &Entity<InputState>, palette: SagePalette) -> Div {
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            Icon::new(IconName::Search)
                .size(px(14.0))
                .text_color(palette.text_muted),
        )
        .child(
            div().flex_1().min_w_0().text_size(px(13.0)).child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(true),
            ),
        )
}

/// Crisp checkbox toggle with accent fill and checkmark when checked.
pub(super) fn checkbox_toggle(
    id: impl Into<SharedString>,
    checked: bool,
    label: &'static str,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(on_click)
        .child(
            div()
                .size(px(15.0))
                .rounded(px(4.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |el| {
                    el.bg(palette.accent).border_color(palette.accent).child(
                        Icon::new(IconName::Check)
                            .size(px(10.5))
                            .text_color(palette.text_inverse),
                    )
                })
                .when(!checked, |el| {
                    el.bg(palette.composer)
                        .border_color(palette.hairline_strong)
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(if checked {
                    palette.text_secondary
                } else {
                    palette.text_dim
                })
                .child(label),
        )
}

pub(super) fn switch_control(
    id: &'static str,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(32.0))
        .h(px(18.0))
        .flex_shrink_0()
        .rounded_full()
        .p(px(3.0))
        .bg(if on {
            palette.accent
        } else {
            palette.hairline_strong
        })
        .flex()
        .items_center()
        .when(on, |el| el.justify_end())
        .cursor_pointer()
        .on_click(on_click)
        .child(div().size(px(12.0)).rounded_full().bg(if on {
            palette.text_inverse
        } else {
            palette.text_secondary
        }))
}

pub(super) fn segmented_bar(palette: SagePalette) -> Div {
    h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline)
}

pub(super) fn segment_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    active: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(10.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(6.0))
        .text_xs()
        .whitespace_nowrap()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.text_color(palette.text_muted)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(on_click)
        .when_some(icon, |el, icon_name| {
            el.child(Icon::new(icon_name).size(px(13.0)))
        })
        .child(label.into())
}

/// Crisp multi-select toggle chip with explicit checkmark + accent border when active.
pub(super) fn toggle_chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(9.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .text_xs()
        .cursor_pointer()
        .when(on, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.accent)
                .text_color(palette.text_primary)
                .font_medium()
                .child(
                    Icon::new(IconName::Check)
                        .size(px(11.5))
                        .text_color(palette.accent_text),
                )
        })
        .when(!on, |el| {
            el.bg(palette.composer)
                .border_color(palette.hairline)
                .text_color(palette.text_dim)
                .hover(move |s| {
                    s.bg(palette.row_hover)
                        .border_color(palette.hairline_strong)
                        .text_color(palette.text_secondary)
                })
        })
        .on_click(on_click)
        .child(label.into())
}

pub(super) fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: IconName,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if disabled {
        palette.text_disabled
    } else {
        palette.text_primary
    };
    h_flex()
        .id(id.into())
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(8.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_xs()
        .font_medium()
        .text_color(fg)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(palette.fill_soft))
                .on_click(on_click)
        })
        .child(Icon::new(icon).xsmall().text_color(fg))
        .child(label.into())
}

pub(super) fn status_badge(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> Div {
    div()
        .px_2()
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_xs()
        .font_medium()
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(label.into())
}

pub(super) fn meta_kv(
    label: &'static str,
    value: impl Into<SharedString>,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .w(px(108.0))
                .flex_shrink_0()
                .text_xs()
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(mono.clone())
                .text_color(palette.text_secondary)
                .truncate()
                .child(value.into()),
        )
}
