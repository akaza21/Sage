//! Reusable Linear-style controls (`switch_control`, `segmented_bar`, `segment_pill`,
//! `action_button`, `icon_action_button`, `chevron_button`, `status_badge`, `meta_kv`).

use gpui::{
    App, ClickEvent, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};

use crate::theme::SagePalette;

/// Understated Linear-style toggle switch (`32x18`).
pub(super) fn switch_control(
    id: impl Into<SharedString>,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .w(px(32.0))
        .h(px(18.0))
        .flex_shrink_0()
        .rounded_full()
        .p(px(2.5))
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
        .child(div().size(px(13.0)).rounded_full().bg(if on {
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
        .rounded(px(7.0))
        .bg(if palette.is_dark {
            palette.card
        } else {
            palette.window
        })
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
        .h(px(25.0))
        .px(px(9.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(5.0))
        .text_size(px(12.0))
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

/// Calm neutral Linear pill button (`bg(row_selected)` + `hairline_strong` border).
pub(super) fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: IconName,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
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
        .rounded(px(7.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(px(12.0))
        .font_medium()
        .text_color(fg)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(palette.fill_soft))
                .on_click(on_click)
        })
        .child(Icon::new(icon).size(px(13.0)).text_color(if disabled {
            palette.text_disabled
        } else {
            palette.text_secondary
        }))
        .child(label.into())
}

/// Calm text-only action button (used for `"Make default"` so it never looks like a checked badge).
pub(super) fn subtle_action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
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
        .on_click(on_click)
        .child(label.into())
}

/// Understated icon-only Linear control button (e.g. Resources refresh).
pub(super) fn icon_action_button(
    id: impl Into<SharedString>,
    icon: IconName,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let fg = if disabled {
        palette.text_disabled
    } else {
        palette.text_muted
    };
    div()
        .id(id.into())
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(7.0))
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .text_color(fg)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| {
                    s.bg(palette.row_hover)
                        .border_color(palette.hairline_strong)
                        .text_color(palette.text_primary)
                })
                .on_click(on_click)
        })
        .child(Icon::new(icon).size(px(13.5)))
}

/// Subtle right-aligned value/action + trailing chevron (`>` / `v`) Linear disclosure button.
pub(super) fn chevron_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    expanded: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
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
        .on_click(on_click)
        .child(label.into())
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

pub(super) fn status_badge(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_size(px(11.0))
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
