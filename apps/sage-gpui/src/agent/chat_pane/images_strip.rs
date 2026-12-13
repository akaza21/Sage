//! Viewed-images horizontal scrollable filmstrip (`Viewed N images`) with subtle right-edge fade
//! and bounded raster image decoding (zero SVG script execution, workspace-contained reads).

use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    AnyElement, Context, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, div, img, linear_color_stop, linear_gradient, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::contract::SageItemId;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::resource::ResourceRef;

use super::ChatPane;
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

const MAX_VIEWED_IMAGES: usize = 16;
const MAX_IMAGE_CACHE: usize = 48;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct CollectedImage {
    pub cache_key: String,
    pub label: String,
    pub caption: String,
    pub data_url: Option<String>,
    pub resource: Option<ResourceRef>,
}

fn raster_format_for_ext(path: &str) -> Option<ImageFormat> {
    let ext = std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

fn raster_format_for_mime(mime: &str) -> Option<ImageFormat> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/webp" => Some(ImageFormat::Webp),
        "image/gif" => Some(ImageFormat::Gif),
        "image/bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

/// Decodes a validated raster `data:image/...;base64,...` URL into a `gpui::Image`.
pub(crate) fn decode_data_url_image(data_url: &str) -> Option<Arc<Image>> {
    let rest = data_url.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(";base64,")?;
    let fmt = raster_format_for_mime(meta)?;
    if b64.len() > (MAX_IMAGE_BYTES * 4) / 3 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    Some(Arc::new(Image::from_bytes(fmt, bytes)))
}

/// Decodes raster image bytes read from a workspace-contained file into a `gpui::Image`.
pub(crate) fn decode_workspace_image(
    state: &WorkbenchState,
    project_id: &str,
    resource: &ResourceRef,
) -> Option<Arc<Image>> {
    let fmt = raster_format_for_ext(&resource.relative_path)?;
    let bytes = state.runtime.read_image_file(project_id, resource).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    Some(Arc::new(Image::from_bytes(fmt, bytes)))
}

/// Collects viewed raster images referenced in a turn (excluding user-attached images already
/// rendered as chips inside the user bubble, bounded to `MAX_VIEWED_IMAGES`).
pub(super) fn collect_turn_images(
    items: &[ItemProjection],
    attachment_ids: &[SageItemId],
) -> Vec<CollectedImage> {
    let mut out: Vec<CollectedImage> = Vec::new();
    for item in items {
        if out.len() >= MAX_VIEWED_IMAGES {
            break;
        }
        match &item.content {
            ItemContent::Image {
                media_type,
                data_url,
                ..
            } => {
                if attachment_ids.iter().any(|aid| aid == &item.id) {
                    continue;
                }
                let ext = media_type.as_str().rsplit('/').next().unwrap_or("img");
                let key = format!("img-item-{}", item.id.as_str());
                out.push(CollectedImage {
                    cache_key: key,
                    label: format!("image-{}.{ext}", out.len() + 1),
                    caption: "Viewed image".to_owned(),
                    data_url: Some(data_url.as_str().to_owned()),
                    resource: None,
                });
            }
            ItemContent::ToolCall { presentation, .. } => match presentation {
                ToolPresentation::ImageView { label, resources } => {
                    for loc in resources.as_slice() {
                        if out.len() >= MAX_VIEWED_IMAGES {
                            break;
                        }
                        if let SafeResourceLocation::Resource { resource } = loc {
                            let rel = resource.relative_path.as_str();
                            if raster_format_for_ext(rel).is_some() {
                                let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                                out.push(CollectedImage {
                                    cache_key: format!(
                                        "img-res-{}:{rel}",
                                        resource.root_id.as_str()
                                    ),
                                    label: name,
                                    caption: label.as_str().to_owned(),
                                    data_url: None,
                                    resource: Some(ResourceRef {
                                        root_id: resource.root_id.as_str().to_owned(),
                                        relative_path: rel.to_owned(),
                                    }),
                                });
                            }
                        }
                    }
                }
                ToolPresentation::Read { label, resources } => {
                    for loc in resources.as_slice() {
                        if out.len() >= MAX_VIEWED_IMAGES {
                            break;
                        }
                        if let SafeResourceLocation::Resource { resource } = loc {
                            let rel = resource.relative_path.as_str();
                            if raster_format_for_ext(rel).is_some() {
                                let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                                out.push(CollectedImage {
                                    cache_key: format!(
                                        "img-res-{}:{rel}",
                                        resource.root_id.as_str()
                                    ),
                                    label: name,
                                    caption: label.as_str().to_owned(),
                                    data_url: None,
                                    resource: Some(ResourceRef {
                                        root_id: resource.root_id.as_str().to_owned(),
                                        relative_path: rel.to_owned(),
                                    }),
                                });
                            }
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    out
}

pub(super) fn resolve_cached_image(
    pane: &mut ChatPane,
    item: &CollectedImage,
    project_id: Option<&str>,
    cx: &mut Context<ChatPane>,
) -> Option<Arc<Image>> {
    if let Some(hit) = pane.image_cache.get(&item.cache_key) {
        return hit.clone();
    }
    while pane.image_cache.len() >= MAX_IMAGE_CACHE {
        if let Some(oldest) = pane.image_cache_order.pop_front() {
            pane.image_cache.remove(&oldest);
        } else {
            break;
        }
    }
    if let Some(url) = item.data_url.as_deref() {
        let decoded = decode_data_url_image(url);
        pane.image_cache
            .insert(item.cache_key.clone(), decoded.clone());
        pane.image_cache_order.push_back(item.cache_key.clone());
        return decoded;
    }
    if let (Some(pid), Some(res)) = (project_id, item.resource.as_ref())
        && let Some(fmt) = raster_format_for_ext(&res.relative_path)
    {
        let key = item.cache_key.clone();
        pane.image_cache.insert(key.clone(), None);
        pane.image_cache_order.push_back(key.clone());
        let runtime = pane.state.read(cx).runtime.clone();
        let pid = pid.to_owned();
        let res = res.clone();
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = runtime.read_image_file(&pid, &res).ok()?;
                    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
                        return None;
                    }
                    Some(Arc::new(Image::from_bytes(fmt, bytes)))
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if let std::collections::hash_map::Entry::Occupied(mut entry) =
                    pane.image_cache.entry(key)
                {
                    entry.insert(decoded);
                    cx.notify();
                }
            });
        })
        .detach();
        return None;
    }
    pane.image_cache.insert(item.cache_key.clone(), None);
    pane.image_cache_order.push_back(item.cache_key.clone());
    None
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
