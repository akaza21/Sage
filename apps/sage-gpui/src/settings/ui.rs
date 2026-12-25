//! Shared Linear-grade card, header, row, and search layout primitives for `SettingsView`.

use gpui::{
    App, ClickEvent, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

pub(super) use super::ui_metrics::{
    card_surface, format_mb, linear_card, metric_tile, utilization_bar,
};
use crate::theme::{SagePalette, density_px};
use crate::ui::KeyboardStop as _;
pub(super) use crate::ui::{
    SegmentSize, action_button, divider, icon_button, inline_pill, section_header, section_heading,
    segment_pill, segmented_bar, status_badge, switch_control,
};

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
                .flex_basis(px(220.0))
                .min_w_0()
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

/// Clean Title Case subsection heading (`15px` SemiBold) + optional `12px` muted subtitle,
/// placed OUTSIDE and ABOVE each grouped Linear card.
pub(super) fn subsection_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    palette: SagePalette,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(2.0))
        .child(section_heading(title, &palette))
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
                .flex_basis(px(180.0))
                .min_w_0()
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

/// Standard padded row container inside a `linear_card` (`px(16)` / `py(13)` at default density).
pub(super) fn card_row() -> Div {
    let py = density_px(10.0, 13.0, 15.0);
    v_flex().w_full().min_w_0().px(px(16.0)).py(px(py))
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
                .flex_basis(px(200.0))
                .min_w_0()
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

pub(super) fn switch_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let control = switch_control(id, label, on, palette, on_click);
    setting_row(label, description, palette, control)
}

/// Clean dark `Search...` input (`32px` height, subtle fill, single hairline).
pub(super) fn search_box(input: &Entity<InputState>, palette: SagePalette) -> Div {
    let field = input.clone();
    h_flex()
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            field.update(cx, |field, cx| field.focus(window, cx));
        })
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

/// Calm text-only action button (used for `"Make default"` so it never looks like a checked badge).
pub(super) fn subtle_action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(9.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(6.0))
        .bg(if palette.is_dark {
            palette.card
        } else {
            palette.window
        })
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(px(11.5))
        .font_medium()
        .text_color(palette.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        .button_stop(label.clone(), &palette)
        .on_click(on_click)
        .child(label)
}

/// Bordered Settings icon control (e.g. refresh) on the shared accessible `ui::icon_button`.
pub(super) fn icon_action_button(
    id: impl Into<SharedString>,
    icon: IconName,
    label: impl Into<SharedString>,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button(id.into(), Icon::new(icon).size(px(13.5)), label)
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .text_color(if disabled {
            palette.text_disabled
        } else {
            palette.text_muted
        })
        .when(disabled, |el| el.cursor_default())
        .when(!disabled, |el| {
            el.hover(move |s| {
                s.bg(palette.row_hover)
                    .border_color(palette.hairline_strong)
                    .text_color(palette.text_primary)
            })
            .keyboard_stop(&palette)
            .on_click(on_click)
        })
}

/// Subtle right-aligned value/action + trailing chevron (`>` / `v`) Linear disclosure button.
pub(super) fn chevron_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    expanded: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(4.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(6.0))
        .text_size(px(12.0))
        .font_medium()
        .text_color(if expanded {
            palette.text_primary
        } else {
            palette.text_secondary
        })
        .when(expanded, |el| el.bg(palette.row_selected))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        .button_stop(label.clone(), &palette)
        .on_click(on_click)
        .child(label)
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(13.0))
            .text_color(palette.text_muted),
        )
}

pub(super) fn meta_kv(
    label: &'static str,
    value: impl Into<SharedString>,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    h_flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .child(
            div()
                .w(px(116.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .font_family(mono.clone())
                .text_color(palette.text_secondary)
                .truncate()
                .child(value.into()),
        )
}
