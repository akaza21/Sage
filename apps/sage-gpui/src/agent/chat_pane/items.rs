//! Transcript message & text block renderers (`C10`–`C12` user bubbles, assistant Markdown).

use gpui::{
    AnyElement, ClipboardItem, Div, Entity, FontWeight, IntoElement, ParentElement, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextView;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FindHighlight {
    pub is_match: bool,
    pub is_active: bool,
}

pub(super) fn subcard_box(palette: &SagePalette) -> Div {
    v_flex()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
}

fn match_pill(active: bool, palette: &SagePalette) -> impl IntoElement {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .bg(if active {
            palette.accent
        } else {
            palette.accent_surface
        })
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if active {
            palette.text_inverse
        } else {
            palette.accent_text
        })
        .child(if active { "Active match" } else { "Match" })
}

fn copy_button(
    id: String,
    tip: &'static str,
    toast: &'static str,
    text: String,
    st: Entity<WorkbenchState>,
) -> Button {
    Button::new(SharedString::from(id))
        .icon(IconName::Copy)
        .ghost()
        .xsmall()
        .compact()
        .tooltip(tip)
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            st.update(cx, |s, cx| {
                s.push_toast(toast, false);
                cx.notify();
            });
        })
}

/// Renders a right-aligned user prompt bubble with Copy action (`C10`) and Find highlight (`C12`).
pub(super) fn render_user_bubble(
    id: String,
    text: String,
    hl: FindHighlight,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let copy = copy_button(id, "Copy prompt", "Copied prompt", text.clone(), st);
    let bubble = div()
        .max_w(px(460.0))
        .px_3p5()
        .py_2p5()
        .rounded(px(14.0))
        .bg(palette.row_selected)
        .when(hl.is_active, |d| d.border_2().border_color(palette.accent))
        .when(hl.is_match && !hl.is_active, |d| {
            d.border_1().border_color(palette.accent)
        })
        .text_size(px(14.0))
        .line_height(px(21.0))
        .text_color(palette.text_primary)
        .child(text);

    v_flex()
        .w_full()
        .items_end()
        .gap(px(4.0))
        .child(bubble)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .when(hl.is_match, |d| d.child(match_pill(hl.is_active, palette)))
                .child(copy),
        )
        .into_any_element()
}

/// Renders unboxed `14px` assistant Markdown (`C11`) with Copy action and Find highlight (`C12`).
pub(super) fn render_assistant_markdown(
    slot_tag: &str,
    item_id: &str,
    text: String,
    hl: FindHighlight,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let copy = copy_button(
        format!("copy-a-{slot_tag}-{item_id}"),
        "Copy response",
        "Copied response",
        text.clone(),
        st,
    );
    let body = div()
        .w_full()
        .text_size(px(14.0))
        .line_height(px(23.0))
        .text_color(palette.text_body)
        .when(hl.is_match, |d| {
            d.px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_color(palette.accent)
        })
        .when(hl.is_active, |d| d.border_2())
        .when(hl.is_match && !hl.is_active, |d| d.border_1())
        .child(
            TextView::markdown(SharedString::from(format!("md-{slot_tag}-{item_id}")), text)
                .selectable(true),
        );

    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(body)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(copy)
                .when(hl.is_match, |d| d.child(match_pill(hl.is_active, palette))),
        )
        .into_any_element()
}

/// Renders an intermediate working Markdown block with optional Find highlight.
pub(super) fn render_working_markdown(
    slot_tag: &str,
    item_id: &str,
    text: String,
    hl: FindHighlight,
    palette: &SagePalette,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(4.0))
        .when(hl.is_match, |d| {
            d.px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_color(palette.accent)
        })
        .when(hl.is_active, |d| d.border_2())
        .when(hl.is_match && !hl.is_active, |d| d.border_1())
        .when(hl.is_match, |d| {
            d.child(h_flex().child(match_pill(hl.is_active, palette)))
        })
        .child(
            TextView::markdown(
                SharedString::from(format!("wmd-{slot_tag}-{item_id}")),
                text,
            )
            .selectable(true),
        )
        .into_any_element()
}

pub(super) fn render_info_pill(text: String, palette: &SagePalette) -> AnyElement {
    div()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .text_xs()
        .text_color(palette.text_secondary)
        .child(text)
        .into_any_element()
}
