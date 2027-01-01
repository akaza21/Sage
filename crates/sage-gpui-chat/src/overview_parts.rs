//! What the sections of `Overview` are built from.

use gpui::{
    Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Stateful, Styled as _, div, px,
};
use gpui_component::{Icon, h_flex, v_flex};

use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, Named as _, tinted_icon, words};

pub fn count_pill(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    words(10.5, palette.text_muted, text.into())
        .flex()
        .items_center()
        .px(px(6.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline)
}

fn section_title(title: &'static str, palette: SagePalette) -> Div {
    words(12.0, palette.text_muted, title).font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn section(palette: SagePalette) -> Div {
    v_flex().border_b_1().border_color(palette.hairline)
}

pub(super) fn marked_title(
    icon: impl Into<Icon>,
    title: &'static str,
    palette: SagePalette,
) -> Div {
    h_flex()
        .gap(px(6.0))
        .child(tinted_icon(icon, 13.0, palette.accent))
        .child(section_title(title, palette))
}

pub(super) fn counted_section<R: IntoElement>(
    title: &'static str,
    count: usize,
    rows: impl IntoIterator<Item = R>,
    palette: SagePalette,
) -> Option<Div> {
    let heading = h_flex()
        .h(px(22.0))
        .px(px(6.0))
        .gap(px(7.0))
        .child(section_title(title, palette))
        .child(count_pill(count.to_string(), palette));
    let section = section(palette).px(px(6.0)).py(px(5.0)).gap(px(2.0));
    (count > 0).then(|| section.child(heading).children(rows))
}

pub(super) fn link_row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    height: f32,
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .named(id)
        .h(px(height))
        .px(px(8.0))
        .gap(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |row| row.bg(palette.row_hover))
        .button_stop(name, &palette)
}

pub(super) fn row_label(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    words(12.0, palette.text_body, text.into())
        .flex_1()
        .min_w_0()
        .truncate()
}

/// A fact beside a name: it gives way before the name does, and keeps a few letters.
pub(super) fn beside_name(fact: Div, text: &str) -> Div {
    if text.chars().count() > 8 {
        fact.flex_shrink(100.0).min_w(ui_px(56.0))
    } else {
        fact.flex_shrink_0()
    }
}

pub(super) fn small_button(
    id: impl Into<SharedString>,
    label: &'static str,
    name: impl Into<SharedString>,
    palette: SagePalette,
) -> Stateful<Div> {
    div()
        .named(id)
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(px(19.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |button| button.bg(palette.row_hover))
        .button_stop(name, &palette)
        .text_size(ui_px(10.5))
        .text_color(palette.text_muted)
        .child(label)
}
