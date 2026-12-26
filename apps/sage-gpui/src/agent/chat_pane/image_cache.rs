//! The pictures of a chat, decoded once and kept while the chat is open.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{AppContext as _, Context, Image, ImageFormat};
use sage_acp_protocol::contract::SageItemId;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::resource::ResourceRef;

use super::ChatPane;
use super::format::file_to_open;
use crate::runtime::BackendRuntime;
use crate::state::LightboxImageItem;

const MAX_VIEWED_IMAGES: usize = 16;
const MAX_NAMES: usize = 256;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_KEPT_BYTES: usize = 256 * 1024 * 1024;

fn raster_format(kind: &str) -> Option<ImageFormat> {
    Some(match kind.trim().to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        _ => return None,
    })
}

fn format_of_file(path: &str) -> Option<ImageFormat> {
    raster_format(Path::new(path).extension()?.to_str()?)
}

fn image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    let fits = !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES;
    fits.then(|| Arc::new(Image::from_bytes(format, bytes)))
}

pub(crate) fn decode_data_url_image(data_url: &str) -> Option<Arc<Image>> {
    let (kind, encoded) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
    let (group, kind) = kind.split_once('/')?;
    let format = raster_format(kind).filter(|_| group.trim().eq_ignore_ascii_case("image"))?;
    if encoded.len() > (MAX_IMAGE_BYTES * 4) / 3 {
        return None;
    }
    let decoder = base64::engine::general_purpose::STANDARD;
    image(format, decoder.decode(encoded).ok()?)
}

pub(crate) fn decode_workspace_image(
    runtime: &BackendRuntime,
    project_id: &str,
    file: &ResourceRef,
) -> Option<Arc<Image>> {
    let format = format_of_file(&file.relative_path)?;
    image(format, runtime.read_image_file(project_id, file).ok()?)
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

pub(super) struct SentPicture {
    pub name: Option<String>,
    pub decoded: Option<Arc<Image>>,
}

#[derive(Default)]
pub(super) struct TurnImages {
    pub viewed: Vec<LightboxImageItem>,
    pub viewed_in_all: usize,
    pub sent: Vec<SentPicture>,
}

/// The pictures of the loaded turns. One that could not be decoded or no longer fits stays as
/// `None`, so it is tried only once.
#[derive(Default)]
pub(super) struct ImageCache {
    images: HashMap<String, Option<Arc<Image>>>,
    last_drawn: HashMap<String, Option<Arc<Image>>>,
    names: HashMap<String, Option<String>>,
}

impl ImageCache {
    fn kept(&mut self, key: &str) -> Option<Option<Arc<Image>>> {
        if let Some((key, image)) = self.last_drawn.remove_entry(key) {
            self.images.insert(key, image);
        }
        self.images.get(key).cloned()
    }

    fn fitting(&self, image: Option<Arc<Image>>) -> Option<Arc<Image>> {
        let kept = self.images.values().chain(self.last_drawn.values());
        let kept_bytes: usize = kept.flatten().map(|image| image.bytes().len()).sum();
        image.filter(|image| kept_bytes + image.bytes().len() <= MAX_KEPT_BYTES)
    }

    fn decoded(&mut self, key: String, data_url: &str) -> Option<Arc<Image>> {
        if let Some(image) = self.kept(&key) {
            return image;
        }
        let image = self.fitting(decode_data_url_image(data_url));
        self.images.insert(key, image.clone());
        image
    }

    fn sent(&mut self, id: &SageItemId, data_url: &str, runtime: &BackendRuntime) -> SentPicture {
        let decoded = self.decoded(format!("att-img-{}", id.as_str()), data_url);
        if let Some(name) = self.names.get(id.as_str()) {
            let name = name.clone();
            return SentPicture { name, decoded };
        }
        let name = match &decoded {
            Some(image) => runtime.attached_image_name(image.bytes()),
            None => runtime.attached_image_name_for_data_url(data_url),
        };
        if self.names.len() >= MAX_NAMES {
            self.names.clear();
        }
        self.names.insert(id.as_str().to_owned(), name.clone());
        SentPicture { name, decoded }
    }

    /// The first pictures an agent looked at, and how many it looked at in all. An agent that
    /// reads a file can also send the picture itself. Files that were not read before are added
    /// to `unread`.
    fn viewed(
        &mut self,
        items: &[ItemProjection],
        sent: &[SageItemId],
        unread: &mut Vec<(String, ResourceRef)>,
    ) -> (Vec<LightboxImageItem>, usize) {
        let mut viewed = Vec::new();
        let (mut pictures, mut files_seen) = (HashSet::new(), HashSet::new());
        let (mut copies_to_come, mut left_out) = (0_usize, 0);
        let mut is_new = |decoded: &Option<Arc<Image>>| {
            (decoded.as_ref()).is_none_or(|image| pictures.insert(image.id))
        };
        for item in items {
            match &item.content {
                ItemContent::Image {
                    media_type,
                    data_url,
                    ..
                } if !sent.contains(&item.id) => {
                    let is_copy = copies_to_come > 0;
                    copies_to_come = copies_to_come.saturating_sub(1);
                    if viewed.len() >= MAX_VIEWED_IMAGES {
                        left_out += usize::from(!is_copy);
                        continue;
                    }
                    let ending = media_type.as_str().rsplit('/').next().unwrap_or("img");
                    let label = format!("image-{}.{ending}", viewed.len() + 1);
                    let key = format!("img-item-{}", item.id.as_str());
                    let decoded = self.decoded(key, data_url.as_str());
                    if is_new(&decoded) {
                        viewed.push(picture(label, "Viewed image".to_owned(), decoded));
                    }
                }
                ItemContent::ToolCall {
                    presentation:
                        ToolPresentation::ImageView { label, resources }
                        | ToolPresentation::Read {
                            label, resources, ..
                        },
                    ..
                } => {
                    let files = resources.as_slice().iter().filter_map(file_to_open);
                    for file in files.filter(|f| format_of_file(&f.relative_path).is_some()) {
                        copies_to_come += 1;
                        let path = file.relative_path.as_str();
                        let key = format!("img-res-{}:{path}", file.root_id);
                        if !files_seen.insert(key.clone()) {
                            continue;
                        }
                        if viewed.len() >= MAX_VIEWED_IMAGES {
                            left_out += 1;
                            continue;
                        }
                        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                        let decoded = self.kept(&key).unwrap_or_else(|| {
                            self.images.insert(key.clone(), None);
                            unread.push((key, file.clone()));
                            None
                        });
                        if is_new(&decoded) {
                            viewed.push(LightboxImageItem {
                                resource: Some(file),
                                ..picture(name, label.as_str().to_owned(), decoded)
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        let total = viewed.len() + left_out;
        (viewed, total)
    }
}

impl ChatPane {
    /// The pictures of every loaded turn, oldest turn first.
    pub(super) fn turn_images(
        &mut self,
        chat_id: Option<&str>,
        project_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<TurnImages> {
        let state = self.state.clone();
        let state = state.read(cx);
        let Some(chat) = chat_id.and_then(|id| state.chat_pages.get(id)) else {
            return Vec::new();
        };
        let (cache, runtime) = (&mut self.images, state.runtime.clone());
        cache.last_drawn = std::mem::take(&mut cache.images);
        let mut unread = Vec::new();
        let turns = self.earlier_turns.chronological_turns(chat).into_iter();
        let turns = turns.map(|(vm, turn, _)| {
            let (items, sent_ids) = (turn.items.as_slice(), vm.attachment_item_ids.as_slice());
            let (viewed, viewed_in_all) = cache.viewed(items, sent_ids, &mut unread);
            let sent = sent_ids.iter().filter_map(|id| {
                let item = items.iter().find(|item| &item.id == id)?;
                let ItemContent::Image { data_url, .. } = &item.content else {
                    return None;
                };
                Some(cache.sent(id, data_url.as_str(), &runtime))
            });
            TurnImages {
                sent: sent.collect(),
                viewed,
                viewed_in_all,
            }
        });
        let turns = turns.collect();
        cache.last_drawn.clear();
        let Some(project_id) = project_id else {
            return turns;
        };
        for (key, file) in unread {
            let (runtime, project_id) = (runtime.clone(), project_id.to_owned());
            let read =
                cx.background_spawn(
                    async move { decode_workspace_image(&runtime, &project_id, &file) },
                );
            cx.spawn(async move |pane, cx| {
                let image = read.await;
                let _ = pane.update(cx, |pane, cx| {
                    let image = pane.images.fitting(image);
                    if let Entry::Occupied(mut entry) = pane.images.images.entry(key) {
                        entry.insert(image);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        turns
    }
}
