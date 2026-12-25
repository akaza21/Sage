//! Transcript assistant prose & shared message helpers (`C10`–`C12`):
//! unboxed full-width `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp,
//! working Markdown blocks, Find match badges, and info pills.

use gpui::{
    AnyElement, Div, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{IconName, h_flex, v_flex};

use super::format::format_relative_clock;
use super::turn_actions::{TurnMessageActions, retry_turn_button};
use crate::state::{SentPrompt, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, copy_and_toast, ghost_icon_button};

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

pub(super) struct AnswerFooter<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub text: &'a str,
    pub completed_at: i64,
    pub retry_prompt: Option<(&'a str, &'a str)>,
    pub chat_id: Option<&'a str>,
    pub actions: TurnMessageActions,
}

pub(super) fn render_answer_footer(
    props: &AnswerFooter<'_>,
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
    let fork = props.actions.fork_button(
        format!("fork-a-{}-{}", props.slot_tag, props.turn_id),
        props.chat_id,
        props.turn_id,
        &st,
    );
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
