use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{App, Image, ImageFormat, RenderImage, SvgRenderer};

use crate::editor::image_tab::drop_render_image;

pub const MAX_HTML_THUMB_ENTRIES: usize = 8;
pub const MAX_HTML_THUMB_ENTRY_BYTES: usize = 256 * 1024;
pub const MAX_HTML_THUMB_TOTAL_BYTES: usize = 1_536 * 1024;

const CARD_THUMB_W: u32 = 112;
const CARD_THUMB_H: u32 = 72;
type CachedHtmlJpeg = (Arc<[u8]>, (u32, u32));
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HtmlThumbKey {
    pub chat_id: String,
    pub artifact_id: String,
    pub content_hash: u64,
    pub is_dark: bool,
}

struct HtmlThumbEntry {
    key: HtmlThumbKey,
    jpeg_bytes: Arc<[u8]>,
    aspect_size: (u32, u32),
    card_thumb: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub struct HtmlThumbCache {
    entries: VecDeque<HtmlThumbEntry>,
}

impl HtmlThumbCache {
    pub fn stats(&self) -> (usize, usize) {
        let bytes = self.entries.iter().map(|entry| entry.jpeg_bytes.len());
        (self.entries.len(), bytes.sum())
    }

    pub fn memory_stat(&self) -> sage_resource_monitor::OwnerMemoryStat {
        let (count, jpeg_bytes) = self.stats();
        let gpu_thumb_bytes: usize = self
            .entries
            .iter()
            .filter(|e| e.card_thumb.is_some())
            .count()
            .saturating_mul((CARD_THUMB_W as usize) * (CARD_THUMB_H as usize) * 4);
        sage_resource_monitor::OwnerMemoryStat {
            owner_key: "mermaid.html_thumb_cache".to_owned(),
            class: sage_resource_monitor::OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: jpeg_bytes.saturating_add(gpu_thumb_bytes) as u64,
            live_count: count,
            cap_bytes: Some(MAX_HTML_THUMB_TOTAL_BYTES as u64),
            cap_count: Some(MAX_HTML_THUMB_ENTRIES),
            active_jobs: 0,
            active_subscriptions: 0,
        }
    }

    fn entry(&self, key: &HtmlThumbKey) -> Option<&HtmlThumbEntry> {
        self.entries.iter().find(|entry| entry.key == *key)
    }

    fn take(&mut self, key: &HtmlThumbKey) -> Option<HtmlThumbEntry> {
        let at = self.entries.iter().position(|entry| entry.key == *key)?;
        self.entries.remove(at)
    }

    pub fn contains_key(&self, key: &HtmlThumbKey) -> bool {
        self.entry(key).is_some()
    }

    pub fn insert_bytes(
        &mut self,
        key: HtmlThumbKey,
        jpeg_bytes: Arc<[u8]>,
        aspect_size: (u32, u32),
    ) -> (bool, Vec<Arc<RenderImage>>) {
        let len = jpeg_bytes.len();
        if len == 0 || len > MAX_HTML_THUMB_ENTRY_BYTES {
            return (false, Vec::new());
        }
        let old = self
            .take(&key)
            .and_then(|entry| entry.card_thumb.map(|card| (entry.jpeg_bytes, card)));
        let (card_thumb, mut evicted) = match old {
            Some((old_bytes, card)) if old_bytes == jpeg_bytes => (Some(card), Vec::new()),
            old => (None, old.map(|(_, card)| card).into_iter().collect()),
        };
        while let (count, bytes) = self.stats()
            && (count >= MAX_HTML_THUMB_ENTRIES || bytes + len > MAX_HTML_THUMB_TOTAL_BYTES)
            && let Some(oldest) = self.entries.pop_front()
        {
            evicted.extend(oldest.card_thumb);
        }
        self.entries.push_back(HtmlThumbEntry {
            key,
            jpeg_bytes,
            aspect_size,
            card_thumb,
        });
        (true, evicted)
    }

    pub fn insert(
        &mut self,
        key: HtmlThumbKey,
        jpeg_bytes: Arc<[u8]>,
        aspect_size: (u32, u32),
        cx: &mut App,
    ) -> bool {
        let (inserted, evicted) = self.insert_bytes(key, jpeg_bytes, aspect_size);
        drop_all(evicted, cx);
        inserted
    }

    pub fn get_jpeg(&mut self, key: &HtmlThumbKey) -> Option<CachedHtmlJpeg> {
        let entry = self.take(key)?;
        let found = (entry.jpeg_bytes.clone(), entry.aspect_size);
        self.entries.push_back(entry);
        Some(found)
    }

    pub fn card_thumb(&self, key: &HtmlThumbKey) -> Option<Arc<RenderImage>> {
        self.entry(key)?.card_thumb.clone()
    }

    pub fn has_card_thumb(&self, key: &HtmlThumbKey) -> bool {
        self.card_thumb(key).is_some()
    }

    pub fn set_card_thumb(&mut self, key: &HtmlThumbKey, thumb: Arc<RenderImage>, cx: &mut App) {
        let entry = self.entries.iter_mut().find(|entry| entry.key == *key);
        let unused = match entry {
            Some(entry) => entry.card_thumb.replace(thumb),
            None => Some(thumb),
        };
        drop_all(unused, cx);
    }

    pub fn purge_chat_raw(&mut self, chat_id: &str) -> Vec<Arc<RenderImage>> {
        let entries = std::mem::take(&mut self.entries);
        let (gone, kept) = entries
            .into_iter()
            .partition(|entry| entry.key.chat_id == chat_id);
        self.entries = kept;
        cards_of(gone)
    }

    pub fn purge_chat(&mut self, chat_id: &str, cx: &mut App) {
        drop_all(self.purge_chat_raw(chat_id), cx);
    }

    pub fn clear(&mut self, cx: &mut App) {
        drop_all(cards_of(std::mem::take(&mut self.entries)), cx);
    }
}

fn cards_of(entries: VecDeque<HtmlThumbEntry>) -> Vec<Arc<RenderImage>> {
    entries
        .into_iter()
        .filter_map(|entry| entry.card_thumb)
        .collect()
}

fn drop_all(images: impl IntoIterator<Item = Arc<RenderImage>>, cx: &mut App) {
    for image in images {
        drop_render_image(image, cx);
    }
}

pub fn decode_jpeg_render_image(jpeg: &[u8], svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    if jpeg.is_empty() || jpeg.len() > MAX_HTML_THUMB_ENTRY_BYTES {
        return None;
    }
    Image::from_bytes(ImageFormat::Jpeg, jpeg.to_vec())
        .to_image_data(svg)
        .ok()
}
pub fn decode_card_thumb(jpeg: &[u8], svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    let full = decode_jpeg_render_image(jpeg, svg.clone())?;
    crate::browser::downscale_render_image(&full, CARD_THUMB_W, CARD_THUMB_H, svg)
}
