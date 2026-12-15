//! GPU-native diagram rasterization cache (byte- and frame-bounded LRU `RenderImage` cache
//! with deterministic GPU atlas eviction, zero cached budget refusals, and display-sized
//! rasterization) plus shared clipboard toast helper.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, ClipboardItem, Entity, RenderImage, SvgRenderer};

use super::normalize::LightboxRasterSpec;
use super::svg_safe::{rasterize_svg_for_display, rasterize_svg_for_lightbox};
use super::{render_mermaid_svg, render_svg_diagram};
use crate::state::WorkbenchState;

const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;
pub const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Cache key combining diagram content, theme, raw-SVG mode, active preset/accent fingerprint,
/// quantized display width, and DPI scale (`V6`).
pub type DiagramCacheKey = (u64, usize, bool, bool, u32, u16, u8);
type Dropped = Vec<Arc<RenderImage>>;

#[derive(Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
}

#[derive(Clone)]
pub enum DiagramEntryState {
    Pending,
    /// Temporarily skipped because cache memory is full; never cached as an error and retries
    /// automatically once off-screen entries evict or the user clicks "Show diagram".
    Deferred,
    Ready(Result<CachedDiagram, String>),
}

impl DiagramEntryState {
    fn byte_size(&self) -> usize {
        if let Self::Ready(Ok(d)) = self {
            d.byte_size
        } else {
            0
        }
    }

    fn take_image(self) -> Option<Arc<RenderImage>> {
        if let Self::Ready(Ok(d)) = self {
            Some(d.render_image)
        } else {
            None
        }
    }
}

struct CachedEntry(DiagramCacheKey, u64, DiagramEntryState);

/// Byte- and frame-bounded LRU raster cache shared across inline diagram views.
pub struct DiagramCache {
    entries: VecDeque<CachedEntry>,
    deferred: HashMap<DiagramCacheKey, (u64, usize)>,
    total_bytes: usize,
    max_bytes: usize,
    frame_gen: u64,
    advance_scheduled: bool,
}

static DIAGRAM_CACHE: OnceLock<Mutex<DiagramCache>> = OnceLock::new();

fn cache_lock() -> &'static Mutex<DiagramCache> {
    DIAGRAM_CACHE.get_or_init(|| Mutex::new(DiagramCache::with_budget(MAX_CACHE_BYTES)))
}

fn drop_all(images: Dropped, cx: &mut App) {
    for image in images {
        crate::editor::image_tab::drop_render_image(image, cx);
    }
}

pub fn make_diagram_cache_key(
    src: &str,
    dark: bool,
    raw: bool,
    max_display_w: f32,
    scale_factor: f32,
) -> DiagramCacheKey {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    let width_bucket =
        ((max_display_w.clamp(160.0, 960.0) / 16.0).round() as u16 * 16).clamp(160, 960);
    let scale_q10 = (scale_factor.clamp(1.0, 2.5) * 10.0).round() as u8;
    let theme_fp = if raw {
        0
    } else {
        crate::theme::active_diagram_theme_fingerprint(dark)
    };
    (
        h.finish(),
        src.len(),
        !raw && dark,
        raw,
        theme_fp,
        width_bucket,
        scale_q10,
    )
}

impl DiagramCache {
    pub fn with_budget(max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(CACHE_CAP),
            deferred: HashMap::new(),
            total_bytes: 0,
            max_bytes,
            frame_gen: 1,
            advance_scheduled: false,
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn advance_frame(&mut self) -> Dropped {
        let finished = self.frame_gen;
        self.frame_gen = self.frame_gen.wrapping_add(1);
        self.advance_scheduled = false;
        self.evict_prior(finished, CACHE_CAP, self.max_bytes)
    }

    fn evict_prior(&mut self, cutoff: u64, max_len: usize, max_bytes: usize) -> Dropped {
        let mut dropped = Vec::new();
        while self.entries.len() > max_len || self.total_bytes > max_bytes {
            let need_bytes = self.entries.len() <= max_len;
            let pos = self.entries.iter().position(|e| {
                e.1 < cutoff
                    && !matches!(e.2, DiagramEntryState::Pending)
                    && (!need_bytes || e.2.byte_size() > 0)
            });
            let Some(pos) = pos else { break };
            if let Some(old) = self.entries.remove(pos) {
                let freed = old.2.byte_size();
                self.total_bytes = self.total_bytes.saturating_sub(freed);
                if freed > 0 {
                    self.deferred.clear();
                }
                if let Some(img) = old.2.take_image() {
                    dropped.push(img);
                }
            }
        }
        dropped
    }

    pub fn finish(&mut self, key: DiagramCacheKey, out: Result<CachedDiagram, String>) -> Dropped {
        let Some(pos) = self.entries.iter().position(|e| e.0 == key) else {
            return out.ok().map(|d| d.render_image).into_iter().collect();
        };
        let Some(old) = self.entries.remove(pos) else {
            return Vec::new();
        };
        self.total_bytes = self.total_bytes.saturating_sub(old.2.byte_size());
        let mut dropped: Dropped = old.2.take_image().into_iter().collect();
        let current_gen = self.frame_gen;
        let eviction_cutoff = old.1;
        match out {
            Ok(d) => {
                if d.byte_size <= self.max_bytes {
                    let cap = CACHE_CAP.saturating_sub(1);
                    dropped.extend(self.evict_prior(
                        eviction_cutoff,
                        cap,
                        self.max_bytes - d.byte_size,
                    ));
                }
                if self.total_bytes.saturating_add(d.byte_size) > self.max_bytes {
                    // Never cache a budget refusal as Ready(Err): drop the image and record the
                    // frame generation + needed byte size so it only retries once evictable
                    // off-screen entries free enough room (preventing visible thrash loops).
                    dropped.push(d.render_image);
                    if self.deferred.len() < MAX_FRAME_CACHE_CAP {
                        self.deferred.insert(key, (current_gen, d.byte_size));
                    }
                    return dropped;
                }
                self.deferred.remove(&key);
                self.total_bytes = self.total_bytes.saturating_add(d.byte_size);
                self.entries.push_back(CachedEntry(
                    key,
                    current_gen,
                    DiagramEntryState::Ready(Ok(d)),
                ));
            }
            Err(err) => {
                self.deferred.remove(&key);
                self.entries.push_back(CachedEntry(
                    key,
                    current_gen,
                    DiagramEntryState::Ready(Err(err)),
                ));
            }
        }
        dropped
    }

    pub fn retry_key(&mut self, key: DiagramCacheKey) -> Dropped {
        self.deferred.remove(&key);
        let mut dropped =
            self.evict_prior(self.frame_gen, CACHE_CAP.saturating_sub(1), self.max_bytes);
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.0 == key && matches!(e.2, DiagramEntryState::Ready(Err(_))))
            && let Some(old) = self.entries.remove(pos)
            && let Some(img) = old.2.take_image()
        {
            dropped.push(img);
        }
        dropped
    }

    pub fn lookup_or_pend(
        &mut self,
        key: DiagramCacheKey,
    ) -> (bool, DiagramEntryState, bool, Dropped) {
        let gen_id = self.frame_gen;
        let sched = !std::mem::replace(&mut self.advance_scheduled, true);
        if let Some(idx) = self.entries.iter().position(|e| e.0 == key)
            && let Some(mut entry) = self.entries.remove(idx)
        {
            entry.1 = gen_id;
            let res = entry.2.clone();
            self.entries.push_back(entry);
            return (sched, res, false, Vec::new());
        }
        let dropped = self.evict_prior(gen_id, CACHE_CAP.saturating_sub(1), self.max_bytes);
        if let Some(&(deferred_gen, last_size)) = self.deferred.get(&key) {
            let evictable_bytes: usize = self
                .entries
                .iter()
                .filter(|e| e.1 < gen_id && !matches!(e.2, DiagramEntryState::Pending))
                .map(|e| e.2.byte_size())
                .sum();
            let can_fit = self
                .total_bytes
                .saturating_sub(evictable_bytes)
                .saturating_add(last_size)
                <= self.max_bytes;
            if deferred_gen == gen_id || !can_fit {
                return (sched, DiagramEntryState::Deferred, false, dropped);
            }
            self.deferred.remove(&key);
        }
        // Keep the previous-width raster visible while a resized width bucket re-renders so
        // resizing the window never flashes back to a loading placeholder (`L3`).
        let fallback_same_diagram = self.entries.iter().rev().find_map(|e| {
            let same_content = e.0.0 == key.0
                && e.0.1 == key.1
                && e.0.2 == key.2
                && e.0.3 == key.3
                && e.0.4 == key.4;
            if same_content && let DiagramEntryState::Ready(Ok(ref d)) = e.2 {
                Some(DiagramEntryState::Ready(Ok(d.clone())))
            } else {
                None
            }
        });
        if self.entries.len() < MAX_FRAME_CACHE_CAP {
            self.entries
                .push_back(CachedEntry(key, gen_id, DiagramEntryState::Pending));
            (
                sched,
                fallback_same_diagram.unwrap_or(DiagramEntryState::Pending),
                true,
                dropped,
            )
        } else {
            (
                sched,
                fallback_same_diagram.unwrap_or(DiagramEntryState::Deferred),
                false,
                dropped,
            )
        }
    }
}

fn advance_frame_gen(cx: &mut App) {
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.advance_frame()
    };
    drop_all(dropped, cx);
}

/// Returns total currently resident bytes in the shared inline diagram cache.
pub fn diagram_cache_bytes() -> usize {
    cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .total_bytes()
}

pub(super) fn retry_cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    max_display_w: f32,
    scale_factor: f32,
    cx: &mut App,
) {
    let key = make_diagram_cache_key(src, dark, raw, max_display_w, scale_factor);
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.retry_key(key)
    };
    drop_all(dropped, cx);
}

/// Display sizing parameters for inline diagram rasterization.
#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
    pub max_display_w: f32,
    pub max_display_h: f32,
    pub scale_factor: f32,
}

pub(super) fn cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    spec: DiagramRasterSpec,
    wb: &Entity<WorkbenchState>,
    cx: &mut App,
) -> DiagramEntryState {
    let key = make_diagram_cache_key(src, dark, raw, spec.max_display_w, spec.scale_factor);
    let (sched, result, spawn, dropped) = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.lookup_or_pend(key)
    };
    drop_all(dropped, cx);
    if sched {
        cx.defer(advance_frame_gen);
    }
    if spawn {
        let (svg, owned, weak) = (cx.svg_renderer(), src.to_owned(), wb.downgrade());
        cx.spawn(async move |cx| {
            let out = cx
                .background_executor()
                .spawn(async move { rasterize_diagram_for_inline(&owned, raw, dark, spec, &svg) })
                .await;
            if let Err(ref err) = out {
                tracing::debug!(error = %err, "inline diagram raster failed");
            }
            cx.update(|cx| {
                let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
                let dropped = st.finish(key, out);
                drop(st);
                drop_all(dropped, cx);
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
    result
}

/// Renders and rasterizes a Mermaid or raw SVG diagram at inline display resolution.
pub fn rasterize_diagram_for_inline(
    src: &str,
    raw: bool,
    dark: bool,
    spec: DiagramRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size) = rasterize_svg_for_display(
        &d.svg,
        d.width,
        d.height,
        spec.max_display_w,
        spec.max_display_h,
        spec.scale_factor,
        svg,
    )?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
    })
}

/// Re-rasterizes a Mermaid or raw SVG diagram at high resolution for the Lightbox viewport & zoom.
/// Callers must release the returned `RenderImage` via `drop_render_image` when the Lightbox closes.
pub fn rasterize_diagram_for_lightbox_view(
    src: &str,
    raw: bool,
    dark: bool,
    spec: LightboxRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size) =
        rasterize_svg_for_lightbox(&d.svg, d.width, d.height, spec, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
    })
}

pub fn rasterize_diagram_for_lightbox(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    rasterize_diagram_for_lightbox_view(
        src,
        raw,
        dark,
        LightboxRasterSpec::default_fit(scale_factor),
        svg,
    )
    .map(|d| d.render_image)
}

pub(crate) fn copy_toast(
    text: String,
    toast: &'static str,
    st: Entity<WorkbenchState>,
    cx: &mut App,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    st.update(cx, |s, cx| {
        s.push_toast(toast, false);
        cx.notify();
    });
}
