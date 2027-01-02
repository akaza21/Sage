//! Shared Linear-grade card, header, row, and search layout primitives for `SettingsView`.

use gpui::{
    App, ClickEvent, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

pub(super) use super::ui_metrics::{
    card_surface, disclosure_bar, dropdown_trigger, format_mb, icon_badge, icon_setting_row,
    linear_card, metric_tiles, muted_text, primary_action_button, row_title, status_dot_label,
    utilization_bar,
};
use sage_gpui_core::loading::{SpinnerSize, render_spinner};
use sage_gpui_core::theme::{SagePalette, density_px, ui_px};
use sage_gpui_core::ui::{CanDisable, KeyboardStop as _, ReadAsDisabled as _, marked_icon_button};
pub(super) use sage_gpui_core::ui::{
    SegmentSize, action_button, divider, section_header, section_heading, segment_pill,
    segmented_bar, status_badge, switch_control,
};
use sage_gpui_core::ui::{fold_icon, outlined_button, tinted_icon};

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
    title: impl IntoElement,
    subtitle: Option<SharedString>,
    palette: SagePalette,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(2.0))
        .child(section_heading(title, &palette))
        .when_some(subtitle, |col, sub| {
            col.child(muted_text(px(12.0), sub, palette).line_height(ui_px(17.0)))
        })
}

/// Subsection heading outside a card with right-aligned count badge or action control.
pub(super) fn subsection_header_with_right(
    title: impl IntoElement,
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
    title: impl IntoElement,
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
    let text = v_flex()
        .flex_1()
        .flex_basis(px(200.0))
        .min_w_0()
        .gap(px(2.0))
        .child(row_title(label, palette).line_height(ui_px(18.0)))
        .child(muted_text(px(12.0), description, palette).line_height(ui_px(17.0)));
    card_row()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .child(text)
        .child(div().flex_shrink_0().max_w_full().child(control))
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
        .rounded(px(7.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(tinted_icon(IconName::Search, 13.5, palette.text_muted))
        .child(
            div().flex_1().min_w_0().text_size(ui_px(12.5)).child(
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
    outlined_button(id, label, &palette)
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .bg(palette.well())
        .text_size(ui_px(11.5))
        .text_color(palette.text_secondary)
        .on_click(on_click)
}

/// Bordered Settings icon control (e.g. refresh) on the shared accessible `ui::icon_button`.
pub(super) fn icon_action_button(
    id: impl Into<SharedString>,
    icon: IconName,
    label: impl Into<SharedString>,
    busy: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> CanDisable {
    let id = id.into();
    let mark = if busy {
        let spinner = SharedString::from(format!("{id}-spinner"));
        render_spinner(spinner, SpinnerSize::Xs, palette.text_muted, true)
    } else {
        Icon::new(icon).size(px(13.5)).into_any_element()
    };
    marked_icon_button(id, mark, label)
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .text_color(palette.text_muted)
        .when(busy, |el| el.cursor_default())
        .when(!busy, |el| {
            el.hover(move |s| {
                s.bg(palette.row_hover)
                    .border_color(palette.hairline_strong)
                    .text_color(palette.text_primary)
            })
            .keyboard_stop(&palette)
            .on_click(on_click)
        })
        .read_as_disabled(busy)
}

/// Subtle right-aligned value/action + trailing chevron (`>` / `v`) Linear disclosure button.
pub(super) fn chevron_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    expanded: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(4.0))
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(6.0))
        .text_size(ui_px(12.0))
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
            fold_icon(expanded)
                .size(px(13.0))
                .text_color(palette.text_muted),
        )
}

pub(super) fn meta_kv(
    label: &'static str,
    value: impl IntoElement,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let value = muted_text(px(12.0), value, palette).text_color(palette.text_secondary);
    h_flex()
        .gap_3()
        .min_w_0()
        .child(
            muted_text(px(12.0), label, palette)
                .w(px(116.0))
                .flex_shrink_0(),
        )
        .child(
            value
                .font_family(mono.clone())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
}
