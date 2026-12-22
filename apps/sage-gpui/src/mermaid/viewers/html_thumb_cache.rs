//! Hard-bounded LRU cache of CDP q90 JPEG frames for instant HTML artifact re-open (`< 15 ms`)
//! and miniature `56x36` inline chat card thumbnails at `0 MB` idle Chromium RAM.

use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{App, Image, ImageFormat, RenderImage, SvgRenderer};

pub const MAX_HTML_THUMB_ENTRIES: usize = 8;
pub const MAX_HTML_THUMB_ENTRY_BYTES: usize = 256 * 1024;
pub const MAX_HTML_THUMB_TOTAL_BYTES: usize = 1_536 * 1024;

const CARD_THUMB_W: u32 = 112;
const CARD_THUMB_H: u32 = 72;

/// Retained compressed JPEG bytes paired with their captured CSS `(width, height)`.
pub type CachedHtmlJpeg = (Arc<[u8]>, (u32, u32));

/// Cache key scoping a retained HTML artifact JPEG to its exact chat, artifact, content revision,
/// and Light/Dark theme so edits (`v1 -> v2`) or theme toggles never flash stale pixels.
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

/// Hard-bounded LRU cache (`<= 8` entries, `<= 256 KiB` per entry, `<= 1.5 MiB` total).
#[derive(Default)]
pub struct HtmlThumbCache {
    entries: VecDeque<HtmlThumbEntry>,
    total_bytes: usize,
}

impl HtmlThumbCache {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn contains_key(&self, key: &HtmlThumbKey) -> bool {
        self.entries.iter().any(|e| &e.key == key)
    }

    /// Inserts compressed JPEG bytes, enforcing entry-size, entry-count, and total-byte caps.
    /// Returns `(inserted, evicted_gpu_textures)` so callers can drop GPU textures via GPUI.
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
        let mut evicted = Vec::new();
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            let same = Arc::ptr_eq(&self.entries[pos].jpeg_bytes, &jpeg_bytes)
                || self.entries[pos].jpeg_bytes.as_ref() == jpeg_bytes.as_ref();
            if same {
                if let Some(mut entry) = self.entries.remove(pos) {
                    entry.aspect_size = aspect_size;
                    self.entries.push_back(entry);
                }
                return (true, evicted);
            }
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.jpeg_bytes.len());
                if let Some(img) = old.card_thumb {
                    evicted.push(img);
                }
            }
        }
        while self.entries.len() >= MAX_HTML_THUMB_ENTRIES
            || self.total_bytes.saturating_add(len) > MAX_HTML_THUMB_TOTAL_BYTES
        {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old.jpeg_bytes.len());
            if let Some(img) = old.card_thumb {
                evicted.push(img);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.entries.push_back(HtmlThumbEntry {
            key,
            jpeg_bytes,
            aspect_size,
            card_thumb: None,
        });
        (true, evicted)
    }

    /// Inserts compressed JPEG bytes and frees any evicted GPU textures through GPUI.
    pub fn insert(
        &mut self,
        key: HtmlThumbKey,
        jpeg_bytes: Arc<[u8]>,
        aspect_size: (u32, u32),
        cx: &mut App,
    ) -> bool {
        let (inserted, evicted) = self.insert_bytes(key, jpeg_bytes, aspect_size);
        for img in evicted {
            crate::editor::image_tab::drop_render_image(img, cx);
        }
        inserted
    }

    /// Looks up cached JPEG bytes and promotes the entry to most-recently-used.
    pub fn get_jpeg(&mut self, key: &HtmlThumbKey) -> Option<CachedHtmlJpeg> {
        let pos = self.entries.iter().position(|e| &e.key == key)?;
        let entry = self.entries.remove(pos)?;
        let out = (Arc::clone(&entry.jpeg_bytes), entry.aspect_size);
        self.entries.push_back(entry);
        Some(out)
    }

    /// Read-only lookup of cached JPEG bytes without mutating LRU order.
    pub fn peek_jpeg(&self, key: &HtmlThumbKey) -> Option<CachedHtmlJpeg> {
        self.entries
            .iter()
            .find(|e| &e.key == key)
            .map(|e| (Arc::clone(&e.jpeg_bytes), e.aspect_size))
    }

    /// Read-only lookup of the downscaled `112x72` GPU thumbnail for the inline chat card.
    pub fn card_thumb(&self, key: &HtmlThumbKey) -> Option<Arc<RenderImage>> {
        self.entries
            .iter()
            .find(|e| &e.key == key)
            .and_then(|e| e.card_thumb.as_ref().map(Arc::clone))
    }

    pub fn has_card_thumb(&self, key: &HtmlThumbKey) -> bool {
        self.entries
            .iter()
            .find(|e| &e.key == key)
            .is_some_and(|e| e.card_thumb.is_some())
    }

    /// Attaches a decoded `112x72` card thumbnail to an existing cache entry, or immediately
    /// drops the GPU texture if the entry was evicted before decode completed.
    pub fn set_card_thumb(&mut self, key: &HtmlThumbKey, thumb: Arc<RenderImage>, cx: &mut App) {
        if let Some(entry) = self.entries.iter_mut().find(|e| &e.key == key) {
            if let Some(old) = entry.card_thumb.replace(thumb) {
                crate::editor::image_tab::drop_render_image(old, cx);
            }
        } else {
            crate::editor::image_tab::drop_render_image(thumb, cx);
        }
    }

    /// Removes every entry for `chat_id`, returning any GPU textures to be dropped.
    pub fn purge_chat_raw(&mut self, chat_id: &str) -> Vec<Arc<RenderImage>> {
        let mut evicted = Vec::new();
        let mut kept = VecDeque::with_capacity(self.entries.len());
        let mut kept_bytes = 0usize;
        for entry in self.entries.drain(..) {
            if entry.key.chat_id == chat_id {
                if let Some(img) = entry.card_thumb {
                    evicted.push(img);
                }
            } else {
                kept_bytes = kept_bytes.saturating_add(entry.jpeg_bytes.len());
                kept.push_back(entry);
            }
        }
        self.entries = kept;
        self.total_bytes = kept_bytes;
        evicted
    }

    /// Removes every entry for `chat_id` and frees their GPU textures through GPUI.
    pub fn purge_chat(&mut self, chat_id: &str, cx: &mut App) {
        for img in self.purge_chat_raw(chat_id) {
            crate::editor::image_tab::drop_render_image(img, cx);
        }
    }

    /// Removes all entries, returning any GPU textures to be dropped.
    pub fn clear_raw(&mut self) -> Vec<Arc<RenderImage>> {
        self.total_bytes = 0;
        self.entries
            .drain(..)
            .filter_map(|e| e.card_thumb)
            .collect()
    }

    /// Removes all entries and frees their GPU textures through GPUI.
    pub fn clear(&mut self, cx: &mut App) {
        for img in self.clear_raw() {
            crate::editor::image_tab::drop_render_image(img, cx);
        }
    }
}

/// Decodes raw q90 JPEG bytes into a GPUI `RenderImage`.
pub fn decode_jpeg_render_image(jpeg: &[u8], svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    if jpeg.is_empty() || jpeg.len() > MAX_HTML_THUMB_ENTRY_BYTES {
        return None;
    }
    Image::from_bytes(ImageFormat::Jpeg, jpeg.to_vec())
        .to_image_data(svg)
        .ok()
}

/// Decodes raw q90 JPEG bytes and downscales to `112x72` BGRA (`32 KB`) for inline chat cards.
pub fn decode_card_thumb(jpeg: &[u8], svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    let full = decode_jpeg_render_image(jpeg, svg.clone())?;
    crate::browser::downscale_render_image(&full, CARD_THUMB_W, CARD_THUMB_H, svg)
}
