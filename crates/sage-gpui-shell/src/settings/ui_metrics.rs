//! Metric tiles, utilization bars, and byte formatting helpers for `SettingsView`.

use gpui::{
    Div, Hsla, IntoElement, ParentElement, Pixels, SharedString, Styled, div, px, relative,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};

use sage_gpui_core::theme::{SagePalette, density_px, ui_px};
use sage_gpui_core::ui::words;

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
                    .text_size(ui_px(18.0))
                    .line_height(ui_px(22.0))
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

pub(crate) fn row_title(text: impl IntoElement, palette: SagePalette) -> Div {
    words(13.0, palette.text_primary, text).font_medium()
}

pub(crate) fn muted_text(
    size: impl Into<Pixels>,
    text: impl IntoElement,
    palette: SagePalette,
) -> Div {
    words(f32::from(size.into()), palette.text_muted, text)
}

/// 28x28 calm leading icon container for icon-led Settings rows.
pub(super) fn icon_badge(icon: impl Into<gpui_component::Icon>, palette: SagePalette) -> Div {
    h_flex()
        .size(px(28.0))
        .rounded(px(7.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline)
        .justify_center()
        .flex_shrink_0()
        .child(sage_gpui_core::ui::tinted_icon(
            icon,
            14.0,
            palette.text_secondary,
        ))
}

/// Icon-led setting row matching `setting_row` rhythm.
pub(super) fn icon_setting_row(
    icon: impl Into<gpui_component::Icon>,
    label: &'static str,
    description: impl Into<SharedString>,
    palette: SagePalette,
    control: impl IntoElement,
) -> Div {
    let py = density_px(10.0, 13.0, 15.0);
    let text = h_flex()
        .flex_1()
        .flex_basis(px(210.0))
        .min_w_0()
        .items_center()
        .gap(px(12.0))
        .child(icon_badge(icon, palette))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(row_title(label, palette).line_height(ui_px(18.0)))
                .child(muted_text(px(12.0), description.into(), palette).line_height(ui_px(17.0))),
        );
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
        .child(text)
        .child(div().flex_shrink_0().max_w_full().child(control))
}

/// Crisp 6px status dot paired with concise status label (e.g. `Ready`, `Signed in`).
pub(super) fn status_dot_label(
    dot_color: Hsla,
    label: impl Into<SharedString>,
    text_color: Hsla,
) -> Div {
    h_flex()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .child(div().size(px(6.0)).rounded_full().bg(dot_color))
        .child(words(12.0, text_color, label.into()))
}

/// Calm ComboBox dropdown trigger backed by `ContextMenu`.
#[expect(clippy::too_many_arguments, reason = "UI trigger builder parameters")]
pub(super) fn dropdown_trigger(
    id: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    width: f32,
    disabled: bool,
    palette: SagePalette,
    bounds: sage_gpui_core::popover::BoundsCell,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _, prelude::FluentBuilder};
    use sage_gpui_core::ui::{KeyboardStop as _, ReadAsDisabled as _, tinted_icon};
    let id = id.into();
    let selector = id.clone();
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(gpui::Role::ComboBox)
        .aria_label(aria_label.into())
        .h(px(30.0))
        .w(px(width))
        .max_w_full()
        .px(px(10.0))
        .gap(px(6.0))
        .justify_between()
        .rounded(px(7.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(ui_px(12.5))
        .text_color(if disabled {
            palette.text_disabled
        } else {
            palette.text_primary
        })
        .child(sage_gpui_core::popover::bounds_tracker(bounds))
        .child(div().flex_1().min_w_0().truncate().child(value.into()))
        .child(tinted_icon(
            gpui_component::IconName::ChevronDown,
            13.0,
            palette.text_muted,
        ))
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .keyboard_stop(&palette)
                .on_click(on_click)
        })
        .when(disabled, |el| el.opacity(0.6).cursor_default())
        .read_as_disabled(disabled)
}

/// Collapsible disclosure bar (e.g. `> Other detected agents 3`, `> Import passwords`).
pub(super) fn disclosure_bar(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    expanded: bool,
    palette: SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _, prelude::FluentBuilder};
    use sage_gpui_core::ui::{KeyboardStop as _, fold_icon, status_badge};
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .gap(px(8.0))
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .button_stop(label.clone(), &palette)
        .on_click(on_click)
        .child(
            fold_icon(expanded)
                .size(px(13.5))
                .text_color(palette.text_muted),
        )
        .child(
            words(12.5, palette.text_secondary, label)
                .font_medium()
                .flex_1()
                .min_w_0(),
        )
        .when_some(count, |row, n| {
            row.child(status_badge(
                n.to_string(),
                palette.row_selected,
                palette.text_muted,
            ))
        })
}

/// Primary blue accent button for high-priority inline actions (e.g. `Choose another file…`).
pub(super) fn primary_action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _, prelude::FluentBuilder};
    use sage_gpui_core::ui::{KeyboardStop as _, ReadAsDisabled as _};
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(6.0))
        .bg(if disabled {
            palette.row_selected
        } else {
            palette.accent
        })
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(if disabled {
            palette.text_disabled
        } else {
            palette.on_accent()
        })
        .flex_shrink_0()
        .whitespace_nowrap()
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(palette.accent_hover))
                .button_stop(label.clone(), &palette)
                .on_click(on_click)
        })
        .child(label)
        .read_as_disabled(disabled)
}
