//! Right-aligned user message bubbles (with soft-fade clamp + `Show full message` + inline
//! clickable image chips) and continuous inline pending follow-ups (`↳ Waiting to be read`).

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, FontWeight, HighlightStyle, Image, ImageSource, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, StyledText, div, hsla, img, prelude::*, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ChatPane;
use super::format::{clamp_prompt_preview, format_relative_clock};
use super::items::{FindHighlight, copy_button, match_pill, retry_button};
use super::md_plain::find_case_insensitive_ranges;
use crate::state::{LightboxImageItem, QueuedPrompt, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct UserImageChip {
    pub label: String,
    pub decoded: Option<Arc<Image>>,
    pub lightbox: LightboxImageItem,
}

pub(super) struct UserBubbleProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub created_at: i64,
    pub expanded: bool,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
    pub hl: FindHighlight<'a>,
    pub attached_images: &'a [UserImageChip],
}

fn highlighted_text_el(
    text: String,
    hl: FindHighlight<'_>,
    occ_offset: usize,
    is_dark: bool,
) -> AnyElement {
    let Some(needle) = hl.query.filter(|q| !q.is_empty()) else {
        return text.into_any_element();
    };
    let ranges = find_case_insensitive_ranges(&text, needle);
    if ranges.is_empty() {
        return text.into_any_element();
    }
    let inactive_bg = if is_dark {
        hsla(42.0 / 360.0, 0.85, 0.55, 0.28)
    } else {
        hsla(45.0 / 360.0, 0.95, 0.55, 0.36)
    };
    let active_bg = if is_dark {
        hsla(32.0 / 360.0, 0.95, 0.55, 0.62)
    } else {
        hsla(32.0 / 360.0, 0.95, 0.52, 0.58)
    };
    let runs: Vec<_> = ranges
        .into_iter()
        .enumerate()
        .map(|(i, range)| {
            let bg = if hl.active_occurrence == Some(occ_offset + i) {
                active_bg
            } else {
                inactive_bg
            };
            (
                range,
                HighlightStyle {
                    background_color: Some(bg),
                    ..Default::default()
                },
            )
        })
        .collect();
    StyledText::new(text)
        .with_highlights(runs)
        .into_any_element()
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
            retry_button(
                format!("retry-u-{}-{}", props.slot_tag, props.item_id),
                props.text.to_owned(),
                cid.to_owned(),
                st.clone(),
            )
        });
    let exp_pane = pane.clone();
    let exp_key = format!("{}-p-{}", props.slot_tag, props.item_id);
    let expanded = effective_expanded;
    let hover_bg = palette.row_hover;

    let body_el: AnyElement = if is_clamped && !expanded {
        let lines: Vec<&str> = preview.lines().collect();
        let (head, tail) = match lines.split_last() {
            Some((last, rest)) if !rest.is_empty() => (rest.join("\n"), (*last).to_owned()),
            _ => (String::new(), preview.clone()),
        };
        let head_matches = props
            .hl
            .query
            .map_or(0, |q| find_case_insensitive_ranges(&head, q).len());
        v_flex()
            .w_full()
            .min_w_0()
            .when(!head.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(palette.text_primary)
                        .child(highlighted_text_el(head, props.hl, 0, palette.is_dark)),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(palette.text_muted)
                    .child(highlighted_text_el(
                        tail,
                        props.hl,
                        head_matches,
                        palette.is_dark,
                    )),
            )
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_size(px(14.0))
            .line_height(px(20.0))
            .text_color(palette.text_primary)
            .child(highlighted_text_el(preview, props.hl, 0, palette.is_dark))
            .into_any_element()
    };

    let all_lb: Vec<LightboxImageItem> = props
        .attached_images
        .iter()
        .map(|c| c.lightbox.clone())
        .collect();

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

/// Renders an inline pending follow-up message directly in the transcript with a quiet
/// `↳ Waiting to be read` caption while running (or `↳ Queued · not sent` + `Send now` when idle).
pub(super) fn render_pending_followup_bubble(
    queued: &QueuedPrompt,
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
    let status_caption = if !chat_running {
        "↳ Queued · not sent"
    } else if queued.steering {
        "↳ Sending follow-up…"
    } else {
        "↳ Waiting to be read"
    };
    let image_count = queued.images.len();

    v_flex()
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
                .max_w(relative(0.80))
                .px(px(16.0))
                .py(px(10.0))
                .gap(px(6.0))
                .rounded(px(20.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(palette.text_primary)
                        .child(queued.text.clone()),
                )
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
