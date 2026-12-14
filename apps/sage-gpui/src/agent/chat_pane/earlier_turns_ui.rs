//! Scroll pagination controls and zero-clone attachment media resolution (`S-61`, `S-73`).

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, Image, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::ItemContent;

use super::super::composer::native_picker::{
    lookup_attached_image_name, lookup_attached_image_name_for_data_url,
};
use super::ChatPane;
use super::images_strip::{
    CollectedImage, collect_turn_images_cached, resolve_cached_data_url_in, resolve_cached_image,
};
use crate::theme::SagePalette;

pub(super) fn render_load_earlier_turns_row(
    slot_tag: &str,
    loading: bool,
    project_id: String,
    chat_id: String,
    cursor: Option<PageCursor>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading {
        "Loading earlier turns…"
    } else {
        "Load earlier turns"
    };
    let icon = if loading {
        IconName::LoaderCircle
    } else {
        IconName::ChevronUp
    };
    div()
        .flex_shrink_0()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id(SharedString::from(format!("load-earlier-{slot_tag}")))
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .when(!loading && cursor.is_some(), |btn| {
                    btn.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            if let Some(cur) = cursor.clone() {
                                let pid = project_id.clone();
                                let cid = chat_id.clone();
                                click_pane.update(cx, |this, cx| {
                                    this.load_earlier_turns(pid, cid, cur, cx);
                                });
                            }
                        })
                })
                .child(
                    Icon::new(icon)
                        .size(px(12.5))
                        .text_color(palette.text_muted),
                )
                .child(label),
        )
        .into_any_element()
}

pub(super) fn render_jump_to_latest_row(
    slot_tag: &str,
    loading_newer: bool,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading_newer {
        "Loading newer turns…"
    } else {
        "Jump to latest messages"
    };
    div()
        .flex_shrink_0()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id(SharedString::from(format!("jump-latest-{slot_tag}")))
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    click_pane.update(cx, |this, cx| this.jump_to_latest_turns(cx));
                })
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.5))
                        .text_color(palette.text_muted),
                )
                .child(label),
        )
        .into_any_element()
}

pub(super) struct ResolvedTurnMedia {
    pub viewed_images: Vec<Vec<CollectedImage>>,
    pub resolved_images: Vec<Vec<Option<Arc<Image>>>>,
    pub attachments: Vec<Vec<Option<Arc<Image>>>>,
    pub attachment_names: Vec<Vec<Option<String>>>,
}

/// Pre-resolves viewed images, decoded attachment thumbnails, and cached attachment filenames
/// across all loaded chronological turns with zero per-frame data URL cloning (`S-73`).
pub(super) fn resolve_chronological_turn_media(
    pane_ref: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    cx: &mut Context<ChatPane>,
) -> ResolvedTurnMedia {
    let state_handle = pane_ref.state.clone();
    let mut viewed_images: Vec<Vec<CollectedImage>> = Vec::new();
    let mut attachments: Vec<Vec<Option<Arc<Image>>>> = Vec::new();
    let mut attachment_names: Vec<Vec<Option<String>>> = Vec::new();

    {
        let s = state_handle.read(cx);
        if let Some(chat) = chat_id.and_then(|id| s.chat_pages.get(id)) {
            let earlier = &pane_ref.earlier_turns;
            let image_cache = &mut pane_ref.image_cache;
            let image_cache_order = &mut pane_ref.image_cache_order;
            let name_cache = &mut pane_ref.attachment_name_cache;

            for (vm, proj, _) in earlier.chronological_turns(chat) {
                let imgs = collect_turn_images_cached(
                    proj.items.as_slice(),
                    vm.attachment_item_ids.as_slice(),
                    image_cache,
                    image_cache_order,
                );
                let mut turn_atts = Vec::with_capacity(vm.attachment_item_ids.len());
                let mut turn_names = Vec::with_capacity(vm.attachment_item_ids.len());
                for (idx, aid) in vm.attachment_item_ids.iter().enumerate() {
                    let Some(item) = proj.items.as_slice().iter().find(|it| &it.id == aid) else {
                        continue;
                    };
                    let ItemContent::Image { data_url, .. } = &item.content else {
                        continue;
                    };
                    let url_str = data_url.as_str();
                    let cache_key = format!("att-img-{}", aid.as_str());
                    let decoded = resolve_cached_data_url_in(
                        image_cache,
                        image_cache_order,
                        &cache_key,
                        url_str,
                    );
                    let name =
                        name_cache.resolve_or_insert(aid.as_str(), idx, url_str.len(), || {
                            match decoded.as_ref() {
                                Some(img) => lookup_attached_image_name(img.bytes()),
                                None => lookup_attached_image_name_for_data_url(url_str),
                            }
                        });
                    turn_atts.push(decoded);
                    turn_names.push(name);
                }
                viewed_images.push(imgs);
                attachments.push(turn_atts);
                attachment_names.push(turn_names);
            }
        }
    }

    let resolved_images: Vec<Vec<Option<Arc<Image>>>> = viewed_images
        .iter()
        .map(|imgs| {
            imgs.iter()
                .map(|img_item| resolve_cached_image(pane_ref, img_item, active_pid, cx))
                .collect()
        })
        .collect();
    ResolvedTurnMedia {
        viewed_images,
        resolved_images,
        attachments,
        attachment_names,
    }
}
