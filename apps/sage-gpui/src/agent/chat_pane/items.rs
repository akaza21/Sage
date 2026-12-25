//! Transcript assistant prose & shared message helpers (`C10`–`C12`):
//! unboxed full-width `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp,
//! working Markdown blocks, Find match badges, and info pills.

use gpui::{
    AnyElement, Div, Entity, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, div,
    prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{IconName, h_flex, v_flex};

use super::annotations::ScopedAnnotationMarks;
use super::format::format_relative_clock;
use super::selectable_md::{ChatScopeSlot, SelectableMarkdown, SelectionScope};
use super::turn_actions::{TurnMessageActions, fork_turn_button, retry_turn_button};
use crate::state::{SentPrompt, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, copy_and_toast, ghost_icon_button};

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FindHighlight<'a> {
    pub is_match: bool,
    pub is_active: bool,
    pub query: Option<&'a str>,
    pub active_seg: Option<usize>,
    pub active_occurrence: Option<usize>,
    pub jump_nonce: u64,
}

pub(super) fn subcard_box(palette: &SagePalette) -> Div {
    v_flex()
        .rounded(px(12.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
}

pub(super) fn copy_button(
    id: String,
    tip: &'static str,
    toast: &'static str,
    text: String,
    st: Entity<WorkbenchState>,
) -> Button {
    ghost_icon_button(SharedString::from(id), IconName::Copy, tip)
        .tooltip_placement(gpui_component::Placement::Bottom)
        .on_click(move |_, _, cx| {
            copy_and_toast(&st, text.clone(), toast, cx);
        })
}

pub(super) struct AssistantMdProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub text: &'a str,
    pub completed_at: i64,
    pub retry_prompt: Option<(&'a str, &'a str)>,
    pub chat_id: Option<&'a str>,
    pub actions: TurnMessageActions,
    pub hl: FindHighlight<'a>,
    pub annotation_marks: Option<&'a ScopedAnnotationMarks>,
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
    let retry = props
        .retry_prompt
        .zip(props.chat_id)
        .map(|((message, text), cid)| {
            retry_turn_button(
                format!("retry-a-{}-{}", props.slot_tag, props.item_id),
                SentPrompt::new(message, text),
                cid.to_owned(),
                props.session_id.to_owned(),
                props.turn_id.to_owned(),
                props.actions.retry_uses_rewind,
                st.clone(),
            )
        });
    let fork = (props.actions.can_fork || props.actions.fork_disabled_reason.is_some())
        .then_some(props.chat_id)
        .flatten()
        .map(|cid| {
            fork_turn_button(
                format!("fork-a-{}-{}", props.slot_tag, props.turn_id),
                format!("fork-a-{}-{}", props.slot_tag, props.turn_id),
                cid.to_owned(),
                props.turn_id.to_owned(),
                props.actions.fork_disabled_reason,
                props.actions.in_flight,
                st,
            )
        });
    h_flex()
        .id("answer-actions")
        .show_when_reached()
        .gap(px(6.0))
        .items_center()
        .child(copy)
        .when_some(retry, |d, btn| d.child(btn))
        .when_some(fork, |d, btn| d.child(btn))
        .when(!time_label.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(time_label),
            )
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
    let mut md = SelectableMarkdown::new(
        SharedString::from(format!("md-{}-{}", props.slot_tag, props.item_id)),
        props.text.to_owned(),
        SelectionScope::ChatPane(ChatScopeSlot::from_tag(props.slot_tag)),
    )
    .state(st.clone())
    .find_item(props.item_id.to_owned(), 0)
    .find_highlight(
        props.hl.query.map(|q| SharedString::from(q.to_owned())),
        props
            .hl
            .active_occurrence
            .filter(|_| props.hl.active_seg == Some(0)),
    )
    .find_jump_nonce(props.hl.jump_nonce)
    .reveal_in(scroll_handle);
    if let Some(marks) = props
        .annotation_marks
        .and_then(|scoped| scoped.for_block(props.item_id, 0))
    {
        md = md.annotation_marks(marks.clone());
    }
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
        .child(md);

    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(body)
        .child(render_assistant_footer(props, st, palette))
        .into_any_element()
}

pub(super) struct WorkingMdProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub hl: FindHighlight<'a>,
    pub annotation_marks: Option<&'a ScopedAnnotationMarks>,
}

/// Renders an intermediate working Markdown block with optional Find highlight.
pub(super) fn render_working_markdown(
    props: &WorkingMdProps<'_>,
    scroll_handle: ScrollHandle,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (slot_tag, item_id, hl) = (props.slot_tag, props.item_id, props.hl);
    let mut md = SelectableMarkdown::new(
        SharedString::from(format!("wmd-{slot_tag}-{item_id}")),
        props.text.to_owned(),
        SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag)),
    )
    .state(st)
    .find_item(item_id.to_owned(), 0)
    .find_highlight(
        hl.query.map(|q| SharedString::from(q.to_owned())),
        hl.active_occurrence.filter(|_| hl.active_seg == Some(0)),
    )
    .find_jump_nonce(hl.jump_nonce)
    .reveal_in(scroll_handle);
    if let Some(marks) = props
        .annotation_marks
        .and_then(|scoped| scoped.for_block(item_id, 0))
    {
        md = md.annotation_marks(marks.clone());
    }
    let selector = format!("wmd-{slot_tag}-{item_id}");
    v_flex()
        .debug_selector(move || selector)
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
        .child(md)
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
