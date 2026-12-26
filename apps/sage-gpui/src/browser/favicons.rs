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
    AnyElement, App, Hsla, Image, ImageFormat, ImageSource, IntoElement as _, ParentElement as _,
    RenderImage, Styled, SvgRenderer, div, img, px,
};
use gpui_component::{Icon, IconName};
use sage_browser::{BrowsingHistory, admit_favicon_png};

use super::omnibox_rules::origin_of_url;
use sage_core::sync::lock;

const MAX_CACHED_FAVICONS: usize = 256;

/// Evaluated inside Chromium on each page until its origin has an icon (`Runtime.evaluate { awaitPromise: true }`).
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

    fn clear(&mut self) {
        for (_, (_, old)) in self.by_origin.drain() {
            self.pending_drops.push(old);
        }
        self.order.clear();
    }
}

static FAVICON_CACHE: OnceLock<Mutex<FaviconCache>> = OnceLock::new();
static FAVICONS_HYDRATED: AtomicBool = AtomicBool::new(false);

fn cache() -> &'static Mutex<FaviconCache> {
    FAVICON_CACHE.get_or_init(|| Mutex::new(FaviconCache::default()))
}

/// Drops any evicted, replaced, or cleared favicon `RenderImage`s from GPUI's GPU sprite atlas (`P2-3`).
pub(crate) fn flush_dropped_favicons(cx: &mut App) {
    for img in std::mem::take(&mut lock(cache()).pending_drops) {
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
    if lock(cache())
        .by_origin
        .get(&norm_origin)
        .is_some_and(|(h, _)| *h == hash)
    {
        return true;
    }
    let Ok(img_data) = Image::from_bytes(ImageFormat::Png, png.to_vec()).to_image_data(svg.clone())
    else {
        return false;
    };
    lock(cache()).insert(norm_origin, hash, img_data);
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
    lock(cache()).clear();
}

/// Removes one origin's in-memory decoded favicon and marks it for GPU atlas eviction (`P2-3`/`P3-8`).
pub(super) fn remove_cached_favicon(origin: &str) {
    if let Some(norm) = origin_of_url(origin) {
        lock(cache()).remove(&norm);
    }
}

/// Renders a 15–16 px site favicon for `url`, falling back to a quiet neutral globe icon (`EE9`).
pub fn render_site_favicon(url: Option<&str>, size_px: f32, fallback_color: Hsla) -> AnyElement {
    if let Some(origin) = url.and_then(origin_of_url)
        && let Some((_, icon)) = lock(cache()).by_origin.get(&origin)
    {
        return div()
            .size(px(size_px))
            .rounded(px(3.0))
            .bg(gpui::white())
            .border_1()
            .border_color(gpui::rgba(0x0000001a))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .overflow_hidden()
            .child(
                img(ImageSource::Render(Arc::clone(icon)))
                    .size(px((size_px - 2.0).max(10.0)))
                    .flex_shrink_0(),
            )
            .into_any_element();
    }
    Icon::new(IconName::Globe)
        .size(px((size_px - 1.5).max(12.0)))
        .text_color(fallback_color)
        .into_any_element()
}

/// Packs raw top-down 32-bit BGRA pixels into a 54-byte uncompressed BMP (`apps/sage-gpui` keeps
/// `image`/`smallvec` out of direct deps under `--locked`) and builds a `RenderImage`.
fn bgra_to_render_image(
    width: u32,
    height: u32,
    bgra: &[u8],
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let file_size = 54u32.checked_add(pixel_bytes)?;
    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header[14..18].copy_from_slice(&40u32.to_le_bytes());
    header[18..22].copy_from_slice(&width.to_le_bytes());
    header[22..26].copy_from_slice(&(-(height as i32)).to_le_bytes());
    header[26..28].copy_from_slice(&1u16.to_le_bytes());
    header[28..30].copy_from_slice(&32u16.to_le_bytes());
    header[34..38].copy_from_slice(&pixel_bytes.to_le_bytes());
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(&header);
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(svg)
        .ok()
}

/// Downscales a decoded `RenderImage` into `(max_w, max_h)` using the shared BGRA box downsampler
/// (`W49-P2-7`, `P2-1`, `P3-6`).
pub(crate) fn downscale_render_image(
    src: &RenderImage,
    max_w: u32,
    max_h: u32,
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let sz = src.size(0);
    let (sw, sh) = (u32::from(sz.width), u32::from(sz.height));
    let bytes = src.as_bytes(0)?;
    if sw == 0
        || sh == 0
        || bytes.len() != (sw as usize).checked_mul(sh as usize)?.checked_mul(4)?
    {
        return None;
    }
    let scale = (max_w as f64 / sw as f64)
        .min(max_h as f64 / sh as f64)
        .min(1.0);
    let tw = ((sw as f64 * scale).round() as u32).clamp(1, max_w);
    let th = ((sh as f64 * scale).round() as u32).clamp(1, max_h);
    let scaled = super::downsample_bgra(bytes, sw, sh, tw, th);
    bgra_to_render_image(tw, th, &scaled, svg)
}

impl super::BrowserPane {
    pub(super) fn apply_captured_favicon(
        &self,
        origin: &str,
        png: &[u8],
        cx: &mut gpui::Context<Self>,
    ) {
        let svg = cx.svg_renderer();
        if cache_favicon_png(origin, png, &svg) {
            flush_dropped_favicons(cx);
            let _ = self
                .state
                .read(cx)
                .runtime
                .browsing_history()
                .record_favicon(origin, png);
        }
    }
}
