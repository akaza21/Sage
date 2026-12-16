//! End-to-end site favicons (`EE9`): Chromium-side capture into 32x32 PNG data URLs,
//! validation via `sage_browser::admit_favicon_png`, bounded in-memory `RenderImage` cache
//! (max 256 origins), and 15–16 px rendering with a neutral globe fallback.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::{
    AnyElement, Hsla, Image, ImageFormat, ImageSource, IntoElement as _, RenderImage, Styled,
    SvgRenderer, img, px,
};
use gpui_component::{Icon, IconName};
use sage_browser::{BrowsingHistory, admit_favicon_png};

use super::omnibox_rules::origin_of_url;

const MAX_CACHED_FAVICONS: usize = 256;

/// Evaluated inside Chromium once per committed origin (`Runtime.evaluate { awaitPromise: true }`).
/// Resolves `<link rel~="icon">` (or `/favicon.ico`), decodes PNG/ICO/SVG inside Chromium's own
/// image decoder onto a 32×32 canvas, and returns a `data:image/png;base64,...` string (or `null`).
pub(super) const FAVICON_CAPTURE_JS: &str = r#"(async () => {
  try {
    const links = Array.from(document.querySelectorAll('link[rel]'));
    const iconLink = links.find((l) => /\bicon\b/i.test(l.rel || '') && l.href);
    const candidates = [];
    if (iconLink && iconLink.href) candidates.push(iconLink.href);
    if (location && /^https?:$/.test(location.protocol)) {
      candidates.push(new URL('/favicon.ico', location.origin).href);
    }
    const drawToPng = (src) => new Promise((resolve) => {
      const im = new Image();
      im.crossOrigin = 'anonymous';
      const timer = setTimeout(() => resolve(null), 1500);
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
      if (href.startsWith('data:image/png;base64,')) return href;
      const direct = await drawToPng(href);
      if (direct) return direct;
      try {
        const res = await fetch(href, { credentials: 'same-origin' });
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
  } catch (_) { return null; }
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

#[derive(Default)]
struct FaviconCache {
    by_origin: HashMap<String, Arc<RenderImage>>,
    order: VecDeque<String>,
}

impl FaviconCache {
    fn insert(&mut self, origin: String, image: Arc<RenderImage>) {
        if !self.by_origin.contains_key(&origin) {
            while self.order.len() >= MAX_CACHED_FAVICONS {
                if let Some(evicted) = self.order.pop_front() {
                    self.by_origin.remove(&evicted);
                }
            }
            self.order.push_back(origin.clone());
        }
        self.by_origin.insert(origin, image);
    }

    fn get(&self, origin: &str) -> Option<Arc<RenderImage>> {
        self.by_origin.get(origin).cloned()
    }

    fn clear(&mut self) {
        self.by_origin.clear();
        self.order.clear();
    }
}

static FAVICON_CACHE: OnceLock<Mutex<FaviconCache>> = OnceLock::new();

fn cache() -> &'static Mutex<FaviconCache> {
    FAVICON_CACHE.get_or_init(|| Mutex::new(FaviconCache::default()))
}

/// Validates and decodes `png` into GPUI's in-memory favicon cache keyed by normalized `origin`.
pub fn cache_favicon_png(origin: &str, png: &[u8], svg: &SvgRenderer) -> bool {
    let Some(norm_origin) = origin_of_url(origin) else {
        return false;
    };
    if admit_favicon_png(png).is_none() {
        return false;
    }
    let Ok(img_data) = Image::from_bytes(ImageFormat::Png, png.to_vec()).to_image_data(svg.clone())
    else {
        return false;
    };
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(norm_origin, img_data);
    true
}

/// Loads persisted favicons from `BrowsingHistory` into the bounded in-memory GPUI cache.
pub(crate) fn hydrate_favicons_from_history(history: &BrowsingHistory, svg: &SvgRenderer) {
    let Ok(rows) = history.load_favicons() else {
        return;
    };
    for (origin, png) in rows {
        cache_favicon_png(&origin, &png, svg);
    }
}

/// Clears all in-memory decoded favicons (called on All-time clear browsing data).
pub(super) fn clear_cached_favicons() {
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Returns whether a decoded favicon is currently cached for `url`'s origin.
pub fn has_cached_favicon(url: &str) -> bool {
    let Some(origin) = origin_of_url(url) else {
        return false;
    };
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&origin)
        .is_some()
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
