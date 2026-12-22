//! GPU-native diagram rasterization cache (byte- and frame-bounded LRU `RenderImage` cache
//! with deterministic GPU atlas eviction, zero cached budget refusals, and display-sized
//! rasterization) plus shared clipboard toast helper.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, Entity, RenderImage};

pub use super::normalize::MAX_CACHE_BYTES;
use super::normalize::shared_viewport_pool_bytes;
pub(super) use super::raster::{CachedDiagram, DiagramRasterSpec, rasterize_diagram_for_inline};
use crate::state::WorkbenchState;

const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;
const MEASURED_SIZE_CACHE_CAP: usize = 64;
type MeasuredSizeKey = (u64, usize, bool);

/// Cache key combining diagram content, theme, raw-SVG mode, active preset/accent fingerprint,
/// and DPI scale (`V4`/`V6`: independent of column width so resizing never re-rasters).
pub type DiagramCacheKey = (u64, usize, bool, bool, u32, u8);
type Dropped = Vec<Arc<RenderImage>>;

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
    measured_sizes: VecDeque<(MeasuredSizeKey, Option<(f32, f32)>)>,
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
    scale_factor: f32,
) -> DiagramCacheKey {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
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
        scale_q10,
    )
}

impl DiagramCache {
    pub fn with_budget(max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(CACHE_CAP),
            measured_sizes: VecDeque::with_capacity(MEASURED_SIZE_CACHE_CAP),
            deferred: HashMap::new(),
            total_bytes: 0,
            max_bytes,
            frame_gen: 1,
            advance_scheduled: false,
        }
    }

    fn record_measured_size(&mut self, key: MeasuredSizeKey, dims: Option<(f32, f32)>) {
        if let Some(pos) = self.measured_sizes.iter().position(|(k, _)| *k == key) {
            self.measured_sizes.remove(pos);
        } else if self.measured_sizes.len() >= MEASURED_SIZE_CACHE_CAP {
            self.measured_sizes.pop_front();
        }
        self.measured_sizes.push_back((key, dims));
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn advance_frame(&mut self) -> Dropped {
        self.advance_frame_within(self.max_bytes)
    }

    pub(super) fn advance_frame_within(&mut self, budget: usize) -> Dropped {
        let finished = self.frame_gen;
        self.frame_gen = self.frame_gen.wrapping_add(1);
        self.advance_scheduled = false;
        self.evict_prior(finished, CACHE_CAP, budget)
    }

    fn evict_prior(&mut self, cutoff: u64, max_len: usize, max_bytes: usize) -> Dropped {
        self.evict_prior_except(cutoff, max_len, max_bytes, None)
    }

    fn evict_prior_except(
        &mut self,
        cutoff: u64,
        max_len: usize,
        max_bytes: usize,
        protect: Option<(u64, usize, bool, bool)>,
    ) -> Dropped {
        let mut dropped = Vec::new();
        while self.entries.len() > max_len || self.total_bytes > max_bytes {
            let need_bytes = self.entries.len() <= max_len;
            let pos = self.entries.iter().position(|e| {
                e.1 < cutoff
                    && protect != Some((e.0.0, e.0.1, e.0.2, e.0.3))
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
        self.finish_within(key, out, self.max_bytes)
    }

    pub(super) fn finish_within(
        &mut self,
        key: DiagramCacheKey,
        out: Result<CachedDiagram, String>,
        budget: usize,
    ) -> Dropped {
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
                self.record_measured_size((key.0, key.1, key.3), Some((d.width, d.height)));
                if d.byte_size <= budget {
                    let cap = CACHE_CAP.saturating_sub(1);
                    dropped.extend(self.evict_prior(eviction_cutoff, cap, budget - d.byte_size));
                }
                if self.total_bytes.saturating_add(d.byte_size) > budget {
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

    fn fallback_same_content(&self, key: DiagramCacheKey) -> Option<DiagramEntryState> {
        self.entries.iter().rev().find_map(|e| {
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
        })
    }

    pub fn lookup_or_pend(
        &mut self,
        key: DiagramCacheKey,
    ) -> (bool, DiagramEntryState, bool, Dropped) {
        self.lookup_or_pend_within(key, self.max_bytes)
    }

    pub(super) fn lookup_or_pend_within(
        &mut self,
        key: DiagramCacheKey,
        budget: usize,
    ) -> (bool, DiagramEntryState, bool, Dropped) {
        let gen_id = self.frame_gen;
        let sched = !std::mem::replace(&mut self.advance_scheduled, true);
        if let Some(idx) = self.entries.iter().position(|e| e.0 == key)
            && let Some(mut entry) = self.entries.remove(idx)
        {
            entry.1 = gen_id;
            let res = entry.2.clone();
            self.entries.push_back(entry);
            // Keep showing the previous-width raster on every render while the resized key is
            // still Pending so hover/streaming notifies never flash "Rendering diagram..." (`W3`).
            let shown = if matches!(res, DiagramEntryState::Pending) {
                self.fallback_same_content(key).unwrap_or(res)
            } else {
                res
            };
            return (sched, shown, false, Vec::new());
        }
        // Look up any ready raster for the same content BEFORE evicting prior entries so near-budget
        // scale transitions never evict their own placeholder and flash "Rendering diagram..." (`V4`).
        let fallback_same_diagram = self.fallback_same_content(key);
        let dropped = self.evict_prior(gen_id, CACHE_CAP.saturating_sub(1), budget);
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
                <= budget;
            if deferred_gen == gen_id || !can_fit {
                return (sched, DiagramEntryState::Deferred, false, dropped);
            }
            self.deferred.remove(&key);
        }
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
        let budget = MAX_CACHE_BYTES.saturating_sub(shared_viewport_pool_bytes());
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.advance_frame_within(budget)
    };
    drop_all(dropped, cx);
}

/// Evicts only off-screen / prior-frame inline rasters down to `target_max` bytes, protecting
/// entries from the active/last painted frame and the active diagram's fallback (`N3`).
pub(super) fn evict_inline_to_budget(
    target_max: usize,
    protect: (u64, usize, bool, bool),
    cx: &mut App,
) {
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = st.frame_gen.saturating_sub(1);
        st.evict_prior_except(cutoff, CACHE_CAP, target_max, Some(protect))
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

/// Computes and caches the intrinsic SVG `(width, height)` of a Mermaid or raw SVG diagram
/// inside the shared `DiagramCache` (`T3`/`V7`), caching failures (`None`) too so invalid inputs
/// are never re-parsed. Callers invoke this only during keyed-state init, off the per-render path.
pub fn measure_diagram_natural_size(source: &str, raw: bool, dark: bool) -> Option<(f32, f32)> {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let key = (hasher.finish(), source.len(), raw);
    {
        let guard = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(_, dims)) = guard.measured_sizes.iter().find(|(k, _)| *k == key) {
            return dims;
        }
        if let Some(dims) = guard.entries.iter().rev().find_map(|e| {
            (e.0.0 == key.0 && e.0.1 == key.1 && e.0.3 == key.2)
                .then_some(&e.2)
                .and_then(|st| match st {
                    DiagramEntryState::Ready(Ok(d)) => Some((d.width, d.height)),
                    _ => None,
                })
        }) {
            return Some(dims);
        }
    }
    let dims = super::raster::compute_diagram_natural_size(source, raw, dark);
    cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record_measured_size(key, dims);
    dims
}

pub(super) fn retry_cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    scale_factor: f32,
    cx: &mut App,
) {
    let key = make_diagram_cache_key(src, dark, raw, scale_factor);
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.retry_key(key)
    };
    drop_all(dropped, cx);
}

pub(super) fn cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    spec: DiagramRasterSpec,
    wb: &Entity<WorkbenchState>,
    cx: &mut App,
) -> DiagramEntryState {
    let key = make_diagram_cache_key(src, dark, raw, spec.scale_factor);
    let (sched, result, spawn, dropped) = {
        let budget = MAX_CACHE_BYTES.saturating_sub(shared_viewport_pool_bytes());
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.lookup_or_pend_within(key, budget)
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
                let budget = MAX_CACHE_BYTES.saturating_sub(shared_viewport_pool_bytes());
                let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
                let dropped = st.finish_within(key, out, budget);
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
