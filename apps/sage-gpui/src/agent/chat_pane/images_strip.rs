//! The pictures of a message and the strip of pictures an agent looked at.

use std::sync::Arc;

use gpui::{
    AnyElement, Image, ImageSource, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, linear_color_stop, linear_gradient, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::ImageSource as SentImage;
use sage_acp_store::{ItemContent, ItemProjection, TextRole};
use sage_core::text::counted;

use super::folds::{flip, fold_header, folds};
use super::turn_ctx::TurnRenderCtx;
use crate::state::LightboxImageItem;
use crate::ui::{fold_icon, words};

fn is_user_message(item: &ItemProjection) -> bool {
    matches!(
        item.content,
        ItemContent::UserPrompt { .. }
            | ItemContent::Text {
                role: TextRole::User,
                ..
            }
    )
}

pub(super) fn picture(
    label: String,
    caption: String,
    decoded: Option<Arc<Image>>,
) -> LightboxImageItem {
    LightboxImageItem {
        label,
        caption,
        decoded,
        data_url: None,
        resource: None,
        render_image: None,
        diagram_source: None,
        text_overlay: None,
        hit_index: None,
    }
}

pub(super) fn images_sent_with(
    message: &ItemProjection,
    ctx: &TurnRenderCtx<'_>,
) -> Vec<LightboxImageItem> {
    let items = ctx.turn.items.as_slice();
    let next_message = (items.iter())
        .filter(|item| item.ordinal > message.ordinal && is_user_message(item))
        .map(|item| item.ordinal)
        .min();
    let sent = items.iter().filter_map(|item| match &item.content {
        ItemContent::Image {
            media_type,
            data_url,
            source: SentImage::User,
        } => Some((item.ordinal, media_type, data_url)),
        _ => None,
    });
    sent.enumerate()
        .filter(|(_, (ordinal, ..))| {
            *ordinal > message.ordinal && next_message.is_none_or(|next| *ordinal < next)
        })
        .map(|(at, (_, media_type, data_url))| {
            let name = ctx.resolved_attachment_names.get(at).cloned().flatten();
            let label = name.unwrap_or_else(|| {
                let ending = media_type.as_str().rsplit('/').next().unwrap_or("png");
                format!("image-{}.{ending}", at + 1)
            });
            let decoded = ctx.resolved_attachments.get(at).cloned().flatten();
            LightboxImageItem {
                data_url: Some(data_url.as_str().to_owned()),
                ..picture(label, "Attached image".to_owned(), decoded)
            }
        })
        .collect()
}

pub(super) fn render_viewed_images(ctx: &TurnRenderCtx<'_>) -> Option<AnyElement> {
    if ctx.viewed_images.is_empty() {
        return None;
    }
    let (pane_ref, palette) = (ctx.pane_ref, ctx.palette);
    let (slot_tag, turn_id) = (pane_ref.slot.tag(), ctx.turn.id.as_str());
    let key = format!("{slot_tag}-imgs-{turn_id}");
    let open = !pane_ref.collapsed_image_strips.contains(&key);
    let label = format!("Viewed {}", counted(ctx.viewed_images.len(), "image"));
    let icon = Icon::new(AssetIcon::Images).text_color(palette.text_muted);
    let header = fold_header(&key)
        .child(icon.size(px(14.0)))
        .child(words(12.5, palette.text_muted, label))
        .child(fold_icon(open).size(px(11.0)).text_color(palette.text_dim));
    let header = folds(header, key, ctx.pane, palette, |pane, key| {
        flip(&mut pane.collapsed_image_strips, key);
    });
    let section = v_flex().gap(px(4.0)).child(header);
    if !open {
        return Some(section.into_any_element());
    }

    let images = ctx.viewed_images.iter().enumerate();
    let images = images.map(|(at, image)| LightboxImageItem {
        data_url: image.data_url.clone(),
        resource: image.resource.clone(),
        ..picture(
            image.label.clone(),
            image.caption.clone(),
            ctx.resolved_images.get(at).cloned().flatten(),
        )
    });
    let images: Vec<_> = images.collect();
    let thumbs = images.iter().enumerate().map(|(at, image)| {
        let (state, all) = (pane_ref.state.clone(), images.clone());
        let thumb = match &image.decoded {
            Some(picture) => img(ImageSource::Image(picture.clone()))
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => {
                let icon = Icon::new(AssetIcon::Images).text_color(palette.text_dim);
                let label = words(10.0, palette.text_dim, image.label.clone());
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(icon.size(px(18.0)))
                    .child(label.max_w(px(124.0)).truncate())
                    .into_any_element()
            }
        };
        div()
            .id(SharedString::from(format!(
                "img-thumb-{slot_tag}-{turn_id}-{at}"
            )))
            .w(px(144.0))
            .h(px(90.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(palette.window)
            .border_1()
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .hover(|thumb| thumb.border_color(palette.text_muted))
            .on_click(move |_, _, cx| {
                let all = all.clone();
                state.update(cx, |s, cx| s.open_lightbox(all, at, cx));
            })
            .child(thumb)
    });
    let strip = h_flex()
        .id(SharedString::from(format!(
            "img-strip-{slot_tag}-{turn_id}"
        )))
        .w_full()
        .gap(px(8.0))
        .py(px(4.0))
        .overflow_x_scroll()
        .children(thumbs);
    let fade = linear_gradient(
        90.0,
        linear_color_stop(palette.card.opacity(0.0), 0.0),
        linear_color_stop(palette.card.opacity(0.92), 1.0),
    );
    let edge = div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(28.0))
        .bg(fade);
    let body = div()
        .relative()
        .ml(px(10.5))
        .pl(px(13.5))
        .border_l_1()
        .border_color(palette.hairline)
        .child(strip)
        .child(edge);
    Some(section.child(body).into_any_element())
}
