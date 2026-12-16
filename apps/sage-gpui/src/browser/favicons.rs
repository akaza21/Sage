//! End-to-end site favicons (`EE9`, `P2-3`, `P2-4`): Chromium-side capture into 32x32 PNG
//! data URLs with a single bounded timeout, validation via `sage_browser::admit_favicon_png`
//! (<= 64 px), byte-deduped bounded in-memory `RenderImage` cache (max 256 origins) that drops
//! replaced/evicted GPU textures via `drop_render_image`, and 15–16 px rendering with globe fallback.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash as _, Hasher as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::{
    AnyElement, App, Hsla, Image, ImageFormat, ImageSource, IntoElement as _, RenderImage, Styled,
    SvgRenderer, img, px,
};
use gpui_component::{Icon, IconName};
use sage_browser::{BrowsingHistory, admit_favicon_png};

use super::omnibox_rules::origin_of_url;

const MAX_CACHED_FAVICONS: usize = 256;

/// Evaluated inside Chromium once per committed origin (`Runtime.evaluate { awaitPromise: true }`).
/// Resolves `<link rel~="icon">` (or `/favicon.ico`), decodes PNG/ICO/SVG inside Chromium's own
/// image decoder onto a 32×32 canvas under a single 1500 ms deadline (`P2-4`), and returns a
/// `data:image/png;base64,...` string (or `null`).
pub(super) const FAVICON_CAPTURE_JS: &str = r#"(async () => {
  const deadline = Date.now() + 1500;
  const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
  const kill = setTimeout(() => { try { ctrl && ctrl.abort(); } catch (_) {} }, 1500);
  try {
    const links = Array.from(document.querySelectorAll('link[rel]'));
    const iconLink = links.find((l) => /\bicon\b/i.test(l.rel || '') && l.href);
    const candidates = [];
    if (iconLink && iconLink.href) candidates.push(iconLink.href);
    if (location && /^https?:$/.test(location.protocol)) {
      candidates.push(new URL('/favicon.ico', location.origin).href);
    }
    const drawToPng = (src) => new Promise((resolve) => {
      const rem = deadline - Date.now();
      if (rem <= 20) return resolve(null);
      const im = new Image();
      im.crossOrigin = 'anonymous';
      const timer = setTimeout(() => resolve(null), rem);
      im.onload = () => {
        clearTimeout(timer);
        try {
          const c = document.createElement('canvas');
          c.width = 32; c.height = 32;
          const ctx = c.getContext('2d');
          if (!ctx) return resolve(null);
          ctx.drawImage(im, 0, 0, 32, 32);
          resolve(c.toDataURL('image/png'));
        } catch (_) { resolve(null); }
      };
      im.onerror = () => { clearTimeout(timer); resolve(null); };
      im.src = src;
    });
    for (const href of candidates) {
      if (Date.now() >= deadline) break;
      if (href.startsWith('data:image/png;base64,')) return href;
      const direct = await drawToPng(href);
      if (direct) return direct;
      if (Date.now() >= deadline) break;
      try {
        const res = await fetch(href, {
          credentials: 'same-origin',
          signal: ctrl ? ctrl.signal : undefined,
        });
        if (!res.ok) continue;
        const blob = await res.blob();
        if (blob.size > 262144) continue;
        const objUrl = URL.createObjectURL(blob);
        const png = await drawToPng(objUrl);
        URL.revokeObjectURL(objUrl);
        if (png) return png;
      } catch (_) {}
    }
    return null;
  } catch (_) { return null; } finally { clearTimeout(kill); }
})()"#;

/// Decodes a `data:image/png;base64,...` string and validates PNG bounds via `sage_browser::admit_favicon_png`.
pub fn decode_admitted_favicon_data_url(raw: &str) -> Option<Vec<u8>> {
    let b64 = raw.trim().strip_prefix("data:image/png;base64,")?;
    if b64.len() > 48 * 1024 {
        return None;
    }
    let bytes = STANDARD.decode(b64).ok()?;
    admit_favicon_png(&bytes)?;
    Some(bytes)
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

#[derive(Default)]
struct FaviconCache {
    by_origin: HashMap<String, (u64, Arc<RenderImage>)>,
    order: VecDeque<String>,
    pending_drops: Vec<Arc<RenderImage>>,
}

impl FaviconCache {
    fn has_same_hash(&self, origin: &str, hash: u64) -> bool {
        self.by_origin.get(origin).is_some_and(|(h, _)| *h == hash)
    }

    fn insert(&mut self, origin: String, hash: u64, image: Arc<RenderImage>) {
        if !self.by_origin.contains_key(&origin) {
            while self.order.len() >= MAX_CACHED_FAVICONS {
                if let Some(evicted) = self.order.pop_front()
                    && let Some((_, old)) = self.by_origin.remove(&evicted)
                {
                    self.pending_drops.push(old);
                }
            }
            self.order.push_back(origin.clone());
        }
        if let Some((_, old)) = self.by_origin.insert(origin, (hash, image)) {
            self.pending_drops.push(old);
        }
    }

    fn remove(&mut self, origin: &str) {
        if let Some((_, old)) = self.by_origin.remove(origin) {
            self.pending_drops.push(old);
            self.order.retain(|o| o != origin);
        }
    }

    fn get(&self, origin: &str) -> Option<Arc<RenderImage>> {
        self.by_origin.get(origin).map(|(_, img)| Arc::clone(img))
    }

    fn clear(&mut self) {
        for (_, (_, old)) in self.by_origin.drain() {
            self.pending_drops.push(old);
        }
        self.order.clear();
    }

    fn take_pending_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_drops)
    }
}

static FAVICON_CACHE: OnceLock<Mutex<FaviconCache>> = OnceLock::new();
static FAVICONS_HYDRATED: AtomicBool = AtomicBool::new(false);

fn cache() -> &'static Mutex<FaviconCache> {
    FAVICON_CACHE.get_or_init(|| Mutex::new(FaviconCache::default()))
}

/// Drops any evicted, replaced, or cleared favicon `RenderImage`s from GPUI's GPU sprite atlas (`P2-3`).
pub(crate) fn flush_dropped_favicons(cx: &mut App) {
    let stale = cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take_pending_drops();
    for img in stale {
        crate::editor::image_tab::drop_render_image(img, cx);
    }
}

/// Validates and decodes `png` into GPUI's in-memory favicon cache keyed by normalized `origin`.
/// Identical bytes for an already-cached origin skip decoding and GPU atlas churn (`P2-3`).
pub fn cache_favicon_png(origin: &str, png: &[u8], svg: &SvgRenderer) -> bool {
    let Some(norm_origin) = origin_of_url(origin) else {
        return false;
    };
    if admit_favicon_png(png).is_none() {
        return false;
    }
    let hash = hash_bytes(png);
    if cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .has_same_hash(&norm_origin, hash)
    {
        return true;
    }
    let Ok(img_data) = Image::from_bytes(ImageFormat::Png, png.to_vec()).to_image_data(svg.clone())
    else {
        return false;
    };
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(norm_origin, hash, img_data);
    true
}

/// Loads persisted favicons from `BrowsingHistory` into the bounded in-memory GPUI cache once
/// per session (until cleared) so opening multiple NTPs never re-decodes cached textures (`P2-3`).
pub(crate) fn hydrate_favicons_from_history(history: &BrowsingHistory, svg: &SvgRenderer) {
    if FAVICONS_HYDRATED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Ok(rows) = history.load_favicons() else {
        FAVICONS_HYDRATED.store(false, Ordering::Release);
        return;
    };
    for (origin, png) in rows {
        cache_favicon_png(&origin, &png, svg);
    }
}

/// Clears all in-memory decoded favicons and marks them for GPU atlas eviction (`P2-3`).
pub(super) fn clear_cached_favicons() {
    FAVICONS_HYDRATED.store(false, Ordering::Release);
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Removes one origin's in-memory decoded favicon and marks it for GPU atlas eviction (`P2-3`/`P3-8`).
pub(super) fn remove_cached_favicon(origin: &str) {
    if let Some(norm) = origin_of_url(origin) {
        cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&norm);
    }
}

/// Renders a 15–16 px site favicon for `url`, falling back to a quiet neutral globe icon (`EE9`).
pub fn render_site_favicon(url: Option<&str>, size_px: f32, fallback_color: Hsla) -> AnyElement {
    if let Some(origin) = url.and_then(origin_of_url)
        && let Some(icon) = cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&origin)
    {
        return img(ImageSource::Render(icon))
            .size(px(size_px))
            .rounded(px(3.0))
            .flex_shrink_0()
            .into_any_element();
    }
    Icon::new(IconName::Globe)
        .size(px((size_px - 1.5).max(12.0)))
        .text_color(fallback_color)
        .into_any_element()
}
