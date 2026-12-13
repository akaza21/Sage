//! Shared `sage-ui-refresh` warm-dark and crisp-light primitives for `SettingsView`.

use gpui::{
    App, ClickEvent, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::theme::SagePalette;

pub(super) fn section_header(
    title: &'static str,
    subtitle: &'static str,
    palette: SagePalette,
) -> Div {
    v_flex()
        .gap(px(2.0))
        .child(
            div()
                .text_base()
                .font_semibold()
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(subtitle),
        )
}

pub(super) fn subcard(palette: SagePalette) -> Div {
    v_flex()
        .p_3()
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
    h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(200.0))
                .gap(px(2.0))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(description),
                ),
        )
        .child(div().flex_shrink_0().max_w_full().child(control))
}

pub(super) fn switch_control(
    id: &'static str,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(30.0))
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
