//! Transcript message & text block renderers (`C10`–`C12`):
//! - Right-aligned `20px` radius `#131317` user bubble (`max-width: 80%`, 6-line clamp + Expand)
//! - Unboxed full-width `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp

use gpui::{
    AnyElement, ClipboardItem, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextView;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ChatPane;
use super::format::{clamp_prompt_preview, format_relative_clock};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FindHighlight {
    pub is_match: bool,
    pub is_active: bool,
}

pub(super) fn subcard_box(palette: &SagePalette) -> Div {
    v_flex()
        .rounded(px(12.0))
        .bg(palette.composer)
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

fn retry_button(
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

pub(super) struct UserBubbleProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub created_at: i64,
    pub expanded: bool,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
    pub hl: FindHighlight,
}

/// Renders a right-aligned `20px` radius `#131317` user bubble (`max-width: 80%`, 6-line clamp).
pub(super) fn render_user_bubble(
    props: &UserBubbleProps<'_>,
    pane: &Entity<ChatPane>,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (preview, is_clamped) = if props.expanded {
        (props.text.to_owned(), clamp_prompt_preview(props.text).1)
    } else {
        clamp_prompt_preview(props.text)
    };
    let time_label = format_relative_clock(props.created_at);
    let copy = copy_button(
        format!("copy-u-{}-{}", props.slot_tag, props.item_id),
        "Copy prompt",
        "Copied prompt",
        props.text.to_owned(),
        st.clone(),
    );
    let retry = props
        .can_retry
        .then_some(props.chat_id)
        .flatten()
        .map(|cid| {
            retry_button(
                format!("retry-u-{}-{}", props.slot_tag, props.item_id),
                props.text.to_owned(),
                cid.to_owned(),
                st,
            )
        });
    let exp_pane = pane.clone();
    let exp_key = format!("{}-p-{}", props.slot_tag, props.item_id);
    let expanded = props.expanded;

    let bubble = v_flex()
        .max_w(relative(0.80))
        .px(px(16.0))
        .py(px(10.0))
        .gap(px(6.0))
        .rounded(px(20.0))
        .bg(palette.composer)
        .border_1()
        .border_color(if props.hl.is_match {
            palette.accent
        } else {
            palette.hairline_strong
        })
        .when(props.hl.is_active, |d| d.border_2())
        .child(
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(14.0))
                .line_height(px(20.0))
                .text_color(palette.text_primary)
                .child(preview),
        )
        .when(is_clamped, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!(
                        "exp-u-{}-{}",
                        props.slot_tag, props.item_id
                    )))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.accent_text)
                    .on_click(move |_, _, cx| {
                        exp_pane.update(cx, |this, cx| {
                            if !this.expanded_prompts.remove(&exp_key) {
                                this.expanded_prompts.insert(exp_key.clone());
                            }
                            cx.notify();
                        });
                    })
                    .child(if expanded { "Collapse" } else { "Expand" }),
            )
        });

    v_flex()
        .w_full()
        .items_end()
        .gap(px(4.0))
        .child(bubble)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .when(props.hl.is_match, |d| {
                    d.child(match_pill(props.hl.is_active, palette))
                })
                .when(!time_label.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(time_label),
                    )
                })
                .child(copy)
                .when_some(retry, |d, btn| d.child(btn)),
        )
        .into_any_element()
}

pub(super) struct AssistantMdProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub completed_at: i64,
    pub retry_prompt: Option<&'a str>,
    pub chat_id: Option<&'a str>,
    pub hl: FindHighlight,
}

/// Renders unboxed `14px` (`lh 22.75px`) assistant prose with Copy / Retry / timestamp.
pub(super) fn render_assistant_markdown(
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
            TextView::markdown(
                SharedString::from(format!("md-{}-{}", props.slot_tag, props.item_id)),
                props.text.to_owned(),
            )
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
                }),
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
