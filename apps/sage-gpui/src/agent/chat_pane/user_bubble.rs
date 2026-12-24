//! Right-aligned user message bubbles (with soft-fade clamp + `Show full message` + inline
//! clickable image chips) and continuous inline pending follow-ups (`↳ Waiting to be read`).

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, FontWeight, Image, ImageSource, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, div, img,
    prelude::*, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ChatPane;
use super::format::{clamp_prompt_preview, format_relative_clock};
use super::items::{FindHighlight, copy_button};
use super::turn_actions::{
    RewindControlProps, TurnMessageActions, fork_turn_button, retry_turn_button,
    rewind_turn_control,
};
use super::user_bubble_body::render_user_bubble_body;
use crate::state::{LightboxImageItem, QueuedPrompt, SentPrompt, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct UserImageChip {
    pub label: String,
    pub decoded: Option<Arc<Image>>,
    pub lightbox: LightboxImageItem,
}

pub(super) struct UserBubbleProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub text: &'a str,
    pub created_at: i64,
    pub expanded: bool,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
    pub actions: TurnMessageActions,
    pub rewind_menu_open: bool,
    pub has_unloaded_newer: bool,
    pub hl: FindHighlight<'a>,
    pub attached_images: &'a [UserImageChip],
}

/// Renders a right-aligned `20px` radius user bubble (`max-width: 80%`, soft-fade 6-line clamp
/// with right-aligned `Show full message` / `Show less` toggle and inline image chips).
pub(super) fn render_user_bubble(
    props: &UserBubbleProps<'_>,
    pane: &Entity<ChatPane>,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let effective_expanded = props.expanded || props.hl.is_active;
    let (preview, is_clamped) = if effective_expanded {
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
            retry_turn_button(
                format!("retry-u-{}-{}", props.slot_tag, props.item_id),
                SentPrompt::new(props.item_id, props.text),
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
                format!("fork-u-{}-{}", props.slot_tag, props.turn_id),
                format!("fork-u-{}-{}", props.slot_tag, props.turn_id),
                cid.to_owned(),
                props.turn_id.to_owned(),
                props.actions.fork_disabled_reason,
                props.actions.in_flight,
                st.clone(),
            )
        });
    let rewind = (props.actions.can_rewind_conversation
        || props.actions.rewind_disabled_reason.is_some())
    .then_some(props.chat_id)
    .flatten()
    .map(|cid| {
        rewind_turn_control(
            RewindControlProps {
                id: format!("rewind-u-{}-{}", props.slot_tag, props.turn_id),
                slot_tag: props.slot_tag,
                chat_id: cid.to_owned(),
                session_id: props.session_id.to_owned(),
                turn_id: props.turn_id.to_owned(),
                can_rewind_files: props.actions.can_rewind_files,
                turns_removed: props.actions.turns_removed,
                has_unloaded_newer: props.has_unloaded_newer,
                menu_open: props.rewind_menu_open,
                disabled_reason: props.actions.rewind_disabled_reason,
                in_flight: props.actions.in_flight,
            },
            pane,
            st.clone(),
            palette,
        )
    });
    let exp_pane = pane.clone();
    let exp_key = format!("{}-p-{}", props.slot_tag, props.item_id);
    let expanded = effective_expanded;
    let hover_bg = palette.row_hover;

    let body_id = format!("{}-{}", props.slot_tag, props.item_id);
    let body_el = render_user_bubble_body(
        &body_id,
        &preview,
        is_clamped && !expanded,
        props.hl,
        palette,
    );

    let all_lb: Vec<LightboxImageItem> = props
        .attached_images
        .iter()
        .map(|c| c.lightbox.clone())
        .collect();

    let bubble = v_flex()
        .debug_selector(move || format!("user-prompt-{body_id}"))
        .min_w_0()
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
        .child(body_el)
        .when(!props.attached_images.is_empty(), |d| {
            let mut row = h_flex().flex_wrap().gap(px(6.0)).pt(px(2.0));
            for (i, chip) in props.attached_images.iter().enumerate() {
                let open_st = st.clone();
                let list = all_lb.clone();
                let thumb: AnyElement = if let Some(im) = chip.decoded.as_ref() {
                    img(ImageSource::Image(im.clone()))
                        .size(px(18.0))
                        .rounded(px(4.0))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    Icon::new(AssetIcon::Images)
                        .size(px(13.0))
                        .text_color(palette.accent_text)
                        .into_any_element()
                };
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!(
                            "uimg-{}-{}-{i}",
                            props.slot_tag, props.item_id
                        )))
                        .h(px(24.0))
                        .px(px(6.0))
                        .gap(px(5.0))
                        .items_center()
                        .rounded(px(6.0))
                        .bg(palette.subcard)
                        .border_1()
                        .border_color(palette.hairline)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |_, _, cx| {
                            let items = list.clone();
                            open_st.update(cx, |s, cx| s.open_lightbox(items, i, cx));
                        })
                        .child(thumb)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.accent_text)
                                .child(chip.label.clone()),
                        ),
                );
            }
            d.child(row)
        })
        .when(is_clamped, |d| {
            d.child(
                h_flex().w_full().justify_end().pt(px(2.0)).child(
                    div()
                        .id(SharedString::from(format!(
                            "exp-u-{}-{}",
                            props.slot_tag, props.item_id
                        )))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_muted)
                        .on_click(move |_, _, cx| {
                            exp_pane.update(cx, |this, cx| {
                                if !this.expanded_prompts.remove(&exp_key) {
                                    this.expanded_prompts.insert(exp_key.clone());
                                }
                                cx.notify();
                            });
                        })
                        .child(if expanded {
                            "Show less"
                        } else {
                            "Show full message"
                        }),
                ),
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
                .when(!time_label.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(time_label),
                    )
                })
                .child(copy)
                .when_some(retry, |d, btn| d.child(btn))
                .when_some(fork, |d, btn| d.child(btn))
                .when_some(rewind, |d, el| d.child(el)),
        )
        .into_any_element()
}

/// Renders an inline pending follow-up message directly in the transcript with a quiet
/// `↳ Waiting to be read` caption while running (or `↳ Queued · not sent` + `Send now` when idle).
pub(super) fn render_pending_followup_bubble(
    queued: &QueuedPrompt,
    held_access: Option<String>,
    chat_id: &str,
    slot_tag: &str,
    chat_running: bool,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let qid = queued.id;
    let cid = chat_id.to_owned();
    let send_cid = chat_id.to_owned();
    let send_st = st.clone();
    let hover_bg = palette.row_hover;
    let status_caption: SharedString = if let Some(access) = held_access {
        format!("↳ Queued · not sent · {access}").into()
    } else if !chat_running {
        "↳ Queued · not sent".into()
    } else if queued.steering {
        "↳ Sending follow-up…".into()
    } else {
        "↳ Waiting to be read".into()
    };
    let image_count = queued.images.len();

    v_flex()
        .debug_selector(move || format!("queued-prompt-{qid}"))
        .w_full()
        .items_end()
        .gap(px(4.0))
        .child(
            h_flex()
                .gap(px(6.0))
                .pr(px(4.0))
                .items_center()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(status_caption)
                .when(!chat_running, |row| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("q-send-{slot_tag}-{qid}")))
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(palette.accent_surface)
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.accent_text)
                            .hover(move |s| s.opacity(0.88))
                            .on_click(move |_, _, cx| {
                                send_st.update(cx, |s, cx| {
                                    s.send_queued_now(&send_cid, qid, cx);
                                });
                            })
                            .child("Send now"),
                    )
                })
                .when(!queued.steering, |row| {
                    row.child(
                        h_flex()
                            .id(SharedString::from(format!("q-del-{slot_tag}-{qid}")))
                            .size(px(18.0))
                            .rounded(px(4.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_, _, cx| {
                                st.update(cx, |s, cx| s.remove_queued_prompt(&cid, qid, cx));
                            })
                            .child(
                                Icon::new(IconName::Close)
                                    .size(px(10.0))
                                    .text_color(palette.text_dim),
                            ),
                    )
                }),
        )
        .child(
            v_flex()
                .min_w_0()
                .max_w(relative(0.80))
                .px(px(16.0))
                .py(px(10.0))
                .gap(px(6.0))
                .rounded(px(20.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(render_user_bubble_body(
                    &format!("q-{slot_tag}-{qid}"),
                    &queued.text,
                    false,
                    FindHighlight::default(),
                    palette,
                ))
                .when(image_count > 0, |b| {
                    b.child(
                        h_flex()
                            .gap(px(5.0))
                            .items_center()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(
                                Icon::new(AssetIcon::Images)
                                    .size(px(12.0))
                                    .text_color(palette.accent_text),
                            )
                            .child(if image_count == 1 {
                                "1 image attached".to_owned()
                            } else {
                                format!("{image_count} images attached")
                            }),
                    )
                }),
        )
        .into_any_element()
}
