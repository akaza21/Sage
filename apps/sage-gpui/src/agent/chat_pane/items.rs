//! Transcript assistant prose & shared message helpers (`C10`–`C12`):
//! unboxed full-width `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp,
//! working Markdown blocks, Find match badges, and info pills.

use gpui::{
    AnyElement, ClipboardItem, Div, Entity, FontWeight, IntoElement, ParentElement, ScrollHandle,
    SharedString, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::format::format_relative_clock;
use super::selectable_md::{ChatScopeSlot, SelectableMarkdown, SelectionScope};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FindHighlight<'a> {
    pub is_match: bool,
    pub is_active: bool,
    pub query: Option<&'a str>,
    pub active_seg: Option<usize>,
    pub active_occurrence: Option<usize>,
}

pub(super) fn subcard_box(palette: &SagePalette) -> Div {
    v_flex()
        .rounded(px(12.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
}

pub(super) fn match_pill(active: bool, palette: &SagePalette) -> impl IntoElement {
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

pub(super) fn copy_button(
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

pub(super) fn retry_button(
    id: String,
    prompt_text: String,
    chat_id: String,
    st: Entity<WorkbenchState>,
) -> Button {
    Button::new(SharedString::from(id))
        .icon(AssetIcon::RefreshCw)
        .ghost()
        .xsmall()
        .compact()
        .tooltip("Retry prompt")
        .on_click(move |_, _, cx| {
            let text = prompt_text.clone();
            let cid = chat_id.clone();
            st.update(cx, |s, cx| {
                let _ = s.dispatch_prompt_to_chat(Some(cid), text, false, cx);
            });
        })
}

pub(super) struct AssistantMdProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub completed_at: i64,
    pub retry_prompt: Option<&'a str>,
    pub chat_id: Option<&'a str>,
    pub hl: FindHighlight<'a>,
}

pub(super) fn render_assistant_footer(
    props: &AssistantMdProps<'_>,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let time_label = format_relative_clock(props.completed_at);
    let copy = copy_button(
        format!("copy-a-{}-{}", props.slot_tag, props.item_id),
        "Copy response",
        "Copied response",
        props.text.to_owned(),
        st.clone(),
    );
    let retry = props.retry_prompt.zip(props.chat_id).map(|(p, cid)| {
        retry_button(
            format!("retry-a-{}-{}", props.slot_tag, props.item_id),
            p.to_owned(),
            cid.to_owned(),
            st,
        )
    });
    h_flex()
        .gap(px(6.0))
        .items_center()
        .child(copy)
        .when_some(retry, |d, btn| d.child(btn))
        .when(!time_label.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(time_label),
            )
        })
        .when(props.hl.is_match, |d| {
            d.child(match_pill(props.hl.is_active, palette))
        })
        .into_any_element()
}

/// Renders unboxed `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp.
pub(super) fn render_assistant_markdown(
    props: &AssistantMdProps<'_>,
    scroll_handle: ScrollHandle,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let body = div()
        .w_full()
        .text_size(px(14.0))
        .line_height(px(22.75))
        .text_color(palette.text_body)
        .when(props.hl.is_match, |d| {
            d.px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_color(palette.accent)
        })
        .when(props.hl.is_active, |d| d.border_2())
        .when(props.hl.is_match && !props.hl.is_active, |d| d.border_1())
        .child(
            SelectableMarkdown::new(
                SharedString::from(format!("md-{}-{}", props.slot_tag, props.item_id)),
                props.text.to_owned(),
                SelectionScope::ChatPane(ChatScopeSlot::from_tag(props.slot_tag)),
            )
            .find_item(props.item_id.to_owned(), 0)
            .find_highlight(
                props.hl.query.map(|q| SharedString::from(q.to_owned())),
                props
                    .hl
                    .active_occurrence
                    .filter(|_| props.hl.active_seg == Some(0)),
            )
            .reveal_in(scroll_handle),
        );

    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(body)
        .child(render_assistant_footer(props, st, palette))
        .into_any_element()
}

/// Renders an intermediate working Markdown block with optional Find highlight.
pub(super) fn render_working_markdown(
    slot_tag: &str,
    item_id: &str,
    text: String,
    hl: FindHighlight<'_>,
    scroll_handle: ScrollHandle,
    palette: &SagePalette,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(4.0))
        .text_size(px(14.0))
        .line_height(px(22.75))
        .text_color(palette.text_secondary)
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
            SelectableMarkdown::new(
                SharedString::from(format!("wmd-{slot_tag}-{item_id}")),
                text,
                SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag)),
            )
            .find_item(item_id.to_owned(), 0)
            .find_highlight(
                hl.query.map(|q| SharedString::from(q.to_owned())),
                hl.active_occurrence.filter(|_| hl.active_seg == Some(0)),
            )
            .reveal_in(scroll_handle),
        )
        .into_any_element()
}

pub(super) fn render_info_pill(text: String, palette: &SagePalette) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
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
