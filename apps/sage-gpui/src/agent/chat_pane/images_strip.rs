//! Viewed-images horizontal scrollable filmstrip (`Viewed N images`) with subtle right-edge fade.

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, Image, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, linear_color_stop, linear_gradient, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::ImageSource as SentImage;
use sage_acp_store::{ItemContent, ItemProjection, TextRole};

use super::ChatPane;
use super::image_cache::CollectedImage;
use super::user_bubble::UserImageChip;
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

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

pub(super) fn images_sent_with(
    message: &ItemProjection,
    turn_items: &[ItemProjection],
    pictures: &[Option<Arc<Image>>],
    names: &[Option<String>],
) -> Vec<UserImageChip> {
    let next_message = (turn_items.iter())
        .filter(|item| item.ordinal > message.ordinal && is_user_message(item))
        .map(|item| item.ordinal)
        .min();
    turn_items
        .iter()
        .filter_map(|item| match &item.content {
            ItemContent::Image {
                media_type,
                data_url,
                source: SentImage::User,
            } => Some((item.ordinal, media_type, data_url)),
            _ => None,
        })
        .enumerate()
        .filter(|(_, (ordinal, ..))| {
            *ordinal > message.ordinal && next_message.is_none_or(|next| *ordinal < next)
        })
        .map(|(idx, (_, media_type, data_url))| {
            let ext = media_type.as_str().rsplit('/').next().unwrap_or("png");
            let label = names
                .get(idx)
                .cloned()
                .flatten()
                .unwrap_or_else(|| format!("image-{}.{ext}", idx + 1));
            let decoded = pictures.get(idx).cloned().flatten();
            UserImageChip {
                lightbox: LightboxImageItem {
                    label: label.clone(),
                    caption: "Attached image".to_owned(),
                    data_url: Some(data_url.as_str().to_owned()),
                    resource: None,
                    decoded: decoded.clone(),
                    render_image: None,
                    diagram_source: None,
                    text_overlay: None,
                    hit_index: None,
                },
                label,
                decoded,
            }
        })
        .collect()
}

pub(super) struct ViewedImagesProps<'a> {
    pub slot_tag: &'a str,
    pub turn_id: &'a str,
    pub images: &'a [CollectedImage],
    pub resolved: &'a [Option<Arc<Image>>],
    pub collapsed: bool,
}

pub(super) fn render_viewed_images_section(
    props: &ViewedImagesProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (slot_tag, turn_id, images, resolved, collapsed) = (
        props.slot_tag,
        props.turn_id,
        props.images,
        props.resolved,
        props.collapsed,
    );
    let count = images.len();
    let label = if count == 1 {
        "Viewed 1 image".to_owned()
    } else {
        format!("Viewed {count} images")
    };
    let toggle_key = format!("{slot_tag}-imgs-{turn_id}");
    let toggle_pane = pane.clone();
    let toggle_k = toggle_key.clone();
    let hover = palette.row_hover;

    let lb_items: Vec<LightboxImageItem> = images
        .iter()
        .enumerate()
        .map(|(i, it)| LightboxImageItem {
            label: it.label.clone(),
            caption: it.caption.clone(),
            data_url: it.data_url.clone(),
            resource: it.resource.clone(),
            decoded: resolved.get(i).and_then(|o| o.clone()),
            render_image: None,
            diagram_source: None,
            text_overlay: None,
            hit_index: None,
        })
        .collect();

    let header = h_flex()
        .id(SharedString::from(toggle_key))
        .h(px(26.0))
        .px(px(4.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            toggle_pane.update(cx, |this, cx| {
                if !this.collapsed_image_strips.remove(&toggle_k) {
                    this.collapsed_image_strips.insert(toggle_k.clone());
                }
                cx.notify();
            });
        })
        .child(
            Icon::new(AssetIcon::Images)
                .size(px(14.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(11.0))
            .text_color(palette.text_dim),
        );

    let mut out = v_flex().gap(px(4.0)).child(header);
    if !collapsed {
        let mut strip = h_flex()
            .id(SharedString::from(format!(
                "img-strip-{slot_tag}-{turn_id}"
            )))
            .w_full()
            .gap(px(8.0))
            .py(px(4.0))
            .overflow_x_scroll();
        for (idx, item) in images.iter().enumerate() {
            let open_st = state.clone();
            let all_items = lb_items.clone();
            let thumb: AnyElement = if let Some(image) = resolved.get(idx).and_then(|o| o.as_ref())
            {
                img(ImageSource::Image(image.clone()))
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            } else {
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(
                        Icon::new(AssetIcon::Images)
                            .size(px(18.0))
                            .text_color(palette.text_dim),
                    )
                    .child(
                        div()
                            .max_w(px(124.0))
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(palette.text_dim)
                            .child(item.label.clone()),
                    )
                    .into_any_element()
            };
            strip = strip.child(
                div()
                    .id(SharedString::from(format!(
                        "img-thumb-{slot_tag}-{turn_id}-{idx}"
                    )))
                    .debug_selector(move || format!("viewed-image-{idx}"))
                    .w(px(144.0))
                    .h(px(90.0))
                    .flex_shrink_0()
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(palette.window)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .cursor_pointer()
                    .hover(|d| d.border_color(palette.text_muted))
                    .on_click(move |_, _, cx| {
                        let list = all_items.clone();
                        open_st.update(cx, |s, cx| s.open_lightbox(list, idx, cx));
                    })
                    .child(thumb),
            );
        }

        let fade_clear = palette.card.opacity(0.0);
        let fade_edge = palette.card.opacity(0.92);
        out = out.child(
            div()
                .relative()
                .ml(px(10.5))
                .pl(px(13.5))
                .border_l_1()
                .border_color(palette.hairline)
                .child(strip)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(28.0))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(fade_clear, 0.0),
                            linear_color_stop(fade_edge, 1.0),
                        )),
                ),
        );
    }

    out.into_any_element()
}
