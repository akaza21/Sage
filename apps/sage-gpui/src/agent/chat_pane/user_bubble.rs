//! Right-aligned user message bubbles with a 6-line clamp, `Show full message` and inline
//! clickable image chips.

use std::sync::Arc;

use gpui::{
    AnyElement, Div, Entity, FontWeight, Image, ImageSource, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _,
    div, img, prelude::*, px, relative,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ChatPane;
use super::format::{clamp_prompt_preview, format_relative_clock};
use super::items::{FindHighlight, copy_button};
use super::turn_actions::{
    RewindControlProps, TurnMessageActions, fork_turn_button, retry_turn_button,
    rewind_turn_control,
};
use super::user_bubble_body::render_user_bubble_body;
use crate::mermaid::JumpAnchorSlot;
use crate::popover::bounds_tracker;
use crate::state::{LightboxImageItem, SentPrompt, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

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
    pub jump_anchor: Option<JumpAnchorSlot>,
    pub attached_images: &'a [UserImageChip],
}

/// Renders a right-aligned `20px` radius user bubble (`max-width: 80%`, 6-line clamp
/// with right-aligned `Show full message` / `Show less` toggle and inline image chips).
pub(super) fn render_user_bubble(
    props: &UserBubbleProps<'_>,
    pane: &Entity<ChatPane>,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let effective_expanded = props.expanded || props.hl.is_active;
    let (own_text, files) = sage_acp_core::split_attached_files(props.text);
    let (preview, is_cut) = clamp_prompt_preview(&own_text);
    let is_clamped = is_cut || !files.is_empty();
    let preview = if effective_expanded {
        props.text.to_owned()
    } else {
        preview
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
                files_stay_changed: props.actions.files_stay_changed,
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
    let (hover_bg, toggle_hover) = (palette.row_hover, palette.fill_soft);

    let body_id = format!("{}-{}", props.slot_tag, props.item_id);
    let body_el = render_user_bubble_body(&body_id, &preview, props.hl, palette);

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
        .bg(palette.accent_surface)
        .border_1()
        .border_color(if props.hl.is_match {
            palette.accent
        } else {
            palette.accent_surface
        })
        .when(props.hl.is_active, |d| d.border_2())
        .children(props.jump_anchor.clone().map(bounds_tracker))
        .child(body_el)
        .when(
            !props.attached_images.is_empty() || !files.is_empty(),
            |d| {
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
                        attached_chip(thumb, chip.label.clone(), palette)
                            .id(SharedString::from(format!(
                                "uimg-{}-{}-{i}",
                                props.slot_tag, props.item_id
                            )))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_, _, cx| {
                                let items = list.clone();
                                open_st.update(cx, |s, cx| s.open_lightbox(items, i, cx));
                            }),
                    );
                }
                d.child(row.children(files.into_iter().map(|file| {
                    let icon = Icon::new(AssetIcon::FileText)
                        .size(px(13.0))
                        .text_color(palette.accent_text);
                    attached_chip(icon.into_any_element(), file.label.to_owned(), palette)
                })))
            },
        )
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
                        .hover(move |s| s.bg(toggle_hover))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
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
                .id("prompt-actions")
                .show_when_reached()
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

fn attached_chip(icon: AnyElement, label: String, palette: &SagePalette) -> Div {
    h_flex()
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(6.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(icon)
        .child(
            div()
                .text_size(px(11.5))
                .text_color(palette.accent_text)
                .child(label),
        )
}
