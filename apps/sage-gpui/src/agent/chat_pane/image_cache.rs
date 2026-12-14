//! Bounded raster image decoding and caching for viewed turn images and user attachments (`S-73`).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use base64::Engine as _;
use gpui::{Context, Image, ImageFormat};
use sage_acp_protocol::contract::SageItemId;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::resource::ResourceRef;

use super::ChatPane;
use crate::state::WorkbenchState;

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

pub(crate) fn decode_data_url_image(data_url: &str) -> Option<Arc<Image>> {
    let (meta, b64) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
    let fmt = raster_format_for_mime(meta)?;
    if b64.len() > (MAX_IMAGE_BYTES * 4) / 3 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES)
        .then(|| Arc::new(Image::from_bytes(fmt, bytes)))
}

pub(crate) fn decode_workspace_image(
    state: &WorkbenchState,
    project_id: &str,
    resource: &ResourceRef,
) -> Option<Arc<Image>> {
    let fmt = raster_format_for_ext(&resource.relative_path)?;
    let bytes = state.runtime.read_image_file(project_id, resource).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES)
        .then(|| Arc::new(Image::from_bytes(fmt, bytes)))
}

/// Collects viewed raster images referenced in a turn (excluding user-attached images already
/// rendered as chips inside the user bubble, bounded to `MAX_VIEWED_IMAGES`).
/// Decodes inline `data_url` images directly into `image_cache` on miss without cloning the
/// base64 URL on cached render frames (`S-73`).
pub(super) fn collect_turn_images_cached(
    items: &[ItemProjection],
    attachment_ids: &[SageItemId],
    image_cache: &mut HashMap<String, Option<Arc<Image>>>,
    image_cache_order: &mut VecDeque<String>,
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
                let _ = resolve_cached_data_url_in(
                    image_cache,
                    image_cache_order,
                    &key,
                    data_url.as_str(),
                );
                out.push(CollectedImage {
                    cache_key: key,
                    label: format!("image-{}.{ext}", out.len() + 1),
                    caption: "Viewed image".to_owned(),
                    data_url: None,
                    resource: None,
                });
            }
            ItemContent::ToolCall {
                presentation:
                    ToolPresentation::ImageView { label, resources }
                    | ToolPresentation::Read { label, resources },
                ..
            } => {
                for loc in resources.as_slice() {
                    if out.len() >= MAX_VIEWED_IMAGES {
                        break;
                    }
                    if let SafeResourceLocation::Resource { resource } = loc {
                        let rel = resource.relative_path.as_str();
                        if raster_format_for_ext(rel).is_some() {
                            let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                            out.push(CollectedImage {
                                cache_key: format!("img-res-{}:{rel}", resource.root_id.as_str()),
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
        }
    }
    out
}

fn insert_cached_image_in(
    image_cache: &mut HashMap<String, Option<Arc<Image>>>,
    image_cache_order: &mut VecDeque<String>,
    key: String,
    val: Option<Arc<Image>>,
) {
    while image_cache.len() >= MAX_IMAGE_CACHE {
        if let Some(oldest) = image_cache_order.pop_front() {
            image_cache.remove(&oldest);
        } else {
            break;
        }
    }
    image_cache.insert(key.clone(), val);
    image_cache_order.push_back(key);
}

pub(super) fn resolve_cached_data_url_in(
    image_cache: &mut HashMap<String, Option<Arc<Image>>>,
    image_cache_order: &mut VecDeque<String>,
    key: &str,
    data_url: &str,
) -> Option<Arc<Image>> {
    if let Some(hit) = image_cache.get(key) {
        return hit.clone();
    }
    let decoded = decode_data_url_image(data_url);
    insert_cached_image_in(
        image_cache,
        image_cache_order,
        key.to_owned(),
        decoded.clone(),
    );
    decoded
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
    if let Some(url) = item.data_url.as_deref() {
        return resolve_cached_data_url_in(
            &mut pane.image_cache,
            &mut pane.image_cache_order,
            &item.cache_key,
            url,
        );
    }
    if let (Some(pid), Some(res)) = (project_id, item.resource.as_ref())
        && let Some(fmt) = raster_format_for_ext(&res.relative_path)
    {
        let key = item.cache_key.clone();
        insert_cached_image_in(
            &mut pane.image_cache,
            &mut pane.image_cache_order,
            key.clone(),
            None,
        );
        let runtime = pane.state.read(cx).runtime.clone();
        let pid = pid.to_owned();
        let res = res.clone();
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = runtime.read_image_file(&pid, &res).ok()?;
                    (!bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES)
                        .then(|| Arc::new(Image::from_bytes(fmt, bytes)))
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
    insert_cached_image_in(
        &mut pane.image_cache,
        &mut pane.image_cache_order,
        item.cache_key.clone(),
        None,
    );
    None
}
