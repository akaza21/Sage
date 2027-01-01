//! Calm Linear dark error cards and semantic banner strips shared by Editor, Agent, and Shell.

use gpui::{AnyElement, Div, Hsla, InteractiveElement as _, Stateful, div, prelude::*, px};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};

use crate::theme::{SagePalette, ui_px};

use super::controls::{tinted_icon, words};
use super::keyboard_stop::{KeyboardStop as _, Named as _};
use super::status::NoticeTone;

const BANNER_TEXT_WIDTH: f32 = 280.0;

/// Reusable calm Linear dark error card (`surface_elevated` + `danger.opacity(0.28)` hairline).
pub fn render_calm_error_card(title: &str, detail: Option<&str>, palette: &SagePalette) -> Div {
    let icon = tinted_icon(IconName::CircleAlert, 14.0, palette.danger.opacity(0.85));
    calm_card(icon, title, detail, palette.danger.opacity(0.28), palette)
}

pub fn calm_card(
    icon: Icon,
    title: &str,
    detail: Option<&str>,
    border: Hsla,
    palette: &SagePalette,
) -> Div {
    let line = |size, color, text: &str| {
        words(size, color, text.to_owned())
            .w_full()
            .min_w_0()
            .whitespace_normal()
    };
    let title = line(12.5, palette.text_primary, title).font_medium();
    let detail =
        detail.map(|text| line(12.0, palette.text_secondary, text).line_height(ui_px(17.0)));
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(9.0))
                .child(div().pt(px(2.0)).flex_shrink_0().child(icon))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(title)
                        .children(detail),
                ),
        )
}

/// Calm editor/workbench banner strip (`surface_elevated` + soft semantic hairline).
pub fn render_calm_banner_strip(
    message: String,
    tone: NoticeTone,
    actions: AnyElement,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .px_3()
        .py_1p5()
        .justify_end()
        .gap_2()
        .bg(palette.surface_elevated)
        .border_b_1()
        .border_color(tone.color(palette).opacity(0.30))
        .child(
            h_flex()
                .flex_grow(1.0)
                .flex_basis(px(BANNER_TEXT_WIDTH))
                .min_w_0()
                .items_center()
                .gap(px(7.0))
                .child(tone.icon(13.0, palette))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(12.0))
                        .text_color(palette.text_primary)
                        .child(message),
                ),
        )
        .child(actions)
        .into_any_element()
}

#[derive(Clone, Copy)]
pub enum BannerActionStyle {
    Pill,
    GhostPrimary,
    GhostMuted,
}

pub fn banner_button(
    id: String,
    icon: Icon,
    label: &'static str,
    style: BannerActionStyle,
    palette: &SagePalette,
) -> Stateful<Div> {
    let is_pill = matches!(style, BannerActionStyle::Pill);
    let (color, hover_color) = match style {
        BannerActionStyle::Pill => (palette.text_primary, palette.text_primary),
        BannerActionStyle::GhostPrimary => (palette.text_secondary, palette.text_primary),
        BannerActionStyle::GhostMuted => (palette.text_muted, palette.text_secondary),
    };
    let hover_fill = if is_pill {
        palette.fill_active
    } else {
        palette.row_hover
    };
    h_flex()
        .named(id)
        .h(px(24.0))
        .px(px(if is_pill { 8.0 } else { 6.5 }))
        .gap(px(4.0))
        .items_center()
        .rounded(px(6.0))
        .when(is_pill, |button| {
            button
                .bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
        })
        .cursor_pointer()
        .button_stop(label, palette)
        .hover(move |button| button.bg(hover_fill).text_color(hover_color))
        .text_size(ui_px(11.5))
        .text_color(color)
        .when(!matches!(style, BannerActionStyle::GhostMuted), |button| {
            button.font_medium()
        })
        .child(icon)
        .child(label)
}
