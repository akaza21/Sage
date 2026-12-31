use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use gpui::{App, AppContext as _, Entity, RenderImage};
use sage_core::sync::lock;

use super::finished::DiagramId;
use super::raster::{CachedDiagram, DiagramRasterSpec, rasterize_diagram_for_inline};
use crate::editor::image_tab::drop_render_image;
use crate::state::WorkbenchState;

pub const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;
const MEASURED_SIZE_CACHE_CAP: usize = 64;

pub(super) static VIEWPORT_POOL_BYTES: AtomicUsize = AtomicUsize::new(0);

type MeasuredSizeKey = ((u64, usize), bool);
pub type DiagramCacheKey = (DiagramId, u8);
type Dropped = Vec<Arc<RenderImage>>;

#[derive(Clone)]
pub enum DiagramEntryState {
    Pending,
    Deferred,
    Ready(Result<CachedDiagram, String>),
}

impl DiagramEntryState {
    pub(super) fn drawn(&self) -> Option<&CachedDiagram> {
        match self {
            Self::Ready(Ok(diagram)) => Some(diagram),
            _ => None,
        }
    }
}

struct CachedEntry {
    key: DiagramCacheKey,
    last_frame: u64,
    state: DiagramEntryState,
}

impl CachedEntry {
    fn bytes(&self) -> usize {
        self.state.drawn().map_or(0, |diagram| diagram.byte_size)
    }

    fn evictable(&self, cutoff: u64) -> bool {
        self.last_frame < cutoff
            && !matches!(self.state, DiagramEntryState::Pending)
            && (self.state.drawn()).is_none_or(|d| Arc::strong_count(&d.render_image) == 1)
    }
}

pub struct DiagramCache {
    entries: VecDeque<CachedEntry>,
    measured_sizes: VecDeque<(MeasuredSizeKey, (f32, f32))>,
    deferred: HashMap<DiagramCacheKey, (u64, usize)>,
    max_bytes: usize,
    frame: u64,
    advance_scheduled: bool,
}

static DIAGRAM_CACHE: LazyLock<Mutex<DiagramCache>> =
    LazyLock::new(|| Mutex::new(DiagramCache::with_budget(MAX_CACHE_BYTES)));

fn shared_cache() -> MutexGuard<'static, DiagramCache> {
    let mut cache = lock(&DIAGRAM_CACHE);
    cache.max_bytes = MAX_CACHE_BYTES.saturating_sub(VIEWPORT_POOL_BYTES.load(Ordering::Acquire));
    cache
}

pub(super) fn drop_all(images: Dropped, cx: &mut App) {
    for image in images {
        drop_render_image(image, cx);
    }
}

pub fn make_diagram_cache_key(src: &str, dark: bool, raw: bool, scale: f32) -> DiagramCacheKey {
    let scale = (scale.clamp(1.0, 2.5) * 10.0).round() as u8;
    (DiagramId::of(src, raw, dark), scale)
}

impl DiagramCache {
    pub fn with_budget(max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            measured_sizes: VecDeque::new(),
            deferred: HashMap::new(),
            max_bytes,
            frame: 1,
            advance_scheduled: false,
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.entries.iter().map(CachedEntry::bytes).sum()
    }

    fn record_measured_size(&mut self, key: MeasuredSizeKey, size: (f32, f32)) {
        self.measured_sizes.retain(|(known, _)| *known != key);
        if self.measured_sizes.len() >= MEASURED_SIZE_CACHE_CAP {
            self.measured_sizes.pop_front();
        }
        self.measured_sizes.push_back((key, size));
    }

    fn measured_size(&self, key: MeasuredSizeKey) -> Option<(f32, f32)> {
        let known = self.measured_sizes.iter().find(|(known, _)| *known == key);
        known.map(|(_, size)| *size).or_else(|| {
            let mut drawn = self.entries.iter().rev().filter(|e| {
                let id = e.key.0;
                (id.text, id.raw) == key
            });
            let drawn = drawn.find_map(|entry| entry.state.drawn())?;
            Some((drawn.width, drawn.height))
        })
    }

    pub fn advance_frame(&mut self) -> Dropped {
        let finished = self.frame;
        self.frame += 1;
        self.advance_scheduled = false;
        self.evict_before(finished, CACHE_CAP, self.max_bytes, None)
    }

    fn evict_before(
        &mut self,
        cutoff: u64,
        max_len: usize,
        max_bytes: usize,
        keep: Option<DiagramId>,
    ) -> Dropped {
        let mut dropped = Vec::new();
        while self.entries.len() > max_len || self.total_bytes() > max_bytes {
            let needs_bytes = self.entries.len() <= max_len;
            let oldest = self.entries.iter().position(|entry| {
                entry.evictable(cutoff)
                    && keep != Some(entry.key.0)
                    && (!needs_bytes || entry.bytes() > 0)
            });
            let Some(old) = oldest.and_then(|at| self.entries.remove(at)) else {
                break;
            };
            if let Some(diagram) = old.state.drawn() {
                self.deferred.clear();
                dropped.push(Arc::clone(&diagram.render_image));
            }
        }
        dropped
    }

    pub fn finish(&mut self, key: DiagramCacheKey, out: Result<CachedDiagram, String>) -> Dropped {
        let old = self.entries.iter().position(|entry| entry.key == key);
        let Some(old) = old.and_then(|at| self.entries.remove(at)) else {
            return out.ok().map(|d| d.render_image).into_iter().collect();
        };
        let replaced = old.state.drawn().map(|d| Arc::clone(&d.render_image));
        let mut dropped = Vec::from_iter(replaced);
        if let Ok(diagram) = &out {
            let size = (diagram.width, diagram.height);
            self.record_measured_size((key.0.text, key.0.raw), size);
            let bytes = diagram.byte_size;
            if let Some(room) = self.max_bytes.checked_sub(bytes) {
                dropped.extend(self.evict_before(old.last_frame, CACHE_CAP - 1, room, None));
            }
            if self.total_bytes() + bytes > self.max_bytes {
                dropped.push(Arc::clone(&diagram.render_image));
                if self.deferred.len() < MAX_FRAME_CACHE_CAP {
                    self.deferred.insert(key, (self.frame, bytes));
                }
                return dropped;
            }
        }
        self.deferred.remove(&key);
        self.push(key, DiagramEntryState::Ready(out));
        dropped
    }

    fn push(&mut self, key: DiagramCacheKey, state: DiagramEntryState) {
        self.entries.push_back(CachedEntry {
            key,
            last_frame: self.frame,
            state,
        });
    }

    fn retry(&mut self, key: DiagramCacheKey) -> Dropped {
        self.deferred.remove(&key);
        let dropped = self.evict_before(self.frame, CACHE_CAP - 1, self.max_bytes, None);
        self.entries.retain(|entry| {
            entry.key != key || !matches!(entry.state, DiagramEntryState::Ready(Err(_)))
        });
        dropped
    }

    fn at_any_scale(&self, id: DiagramId) -> Option<DiagramEntryState> {
        let mut same = self.entries.iter().rev().filter(|entry| entry.key.0 == id);
        same.find(|entry| entry.state.drawn().is_some())
            .map(|entry| entry.state.clone())
    }

    pub fn lookup_or_pend(
        &mut self,
        key: DiagramCacheKey,
    ) -> (bool, DiagramEntryState, bool, Dropped) {
        let schedules = !std::mem::replace(&mut self.advance_scheduled, true);
        let known = self.entries.iter().position(|entry| entry.key == key);
        if let Some(entry) = known.and_then(|at| self.entries.remove(at)) {
            let mut shown = entry.state.clone();
            self.push(key, entry.state);
            if matches!(shown, DiagramEntryState::Pending) {
                shown = self.at_any_scale(key.0).unwrap_or(shown);
            }
            return (schedules, shown, false, Vec::new());
        }
        let other_scale = self.at_any_scale(key.0);
        let dropped = self.evict_before(self.frame, CACHE_CAP - 1, self.max_bytes, None);
        if let Some(&(since, bytes)) = self.deferred.get(&key) {
            let staying = self.entries.iter().filter(|e| !e.evictable(self.frame));
            let staying: usize = staying.map(CachedEntry::bytes).sum();
            if since == self.frame || staying + bytes > self.max_bytes {
                return (schedules, DiagramEntryState::Deferred, false, dropped);
            }
            self.deferred.remove(&key);
        }
        let draws = self.entries.len() < MAX_FRAME_CACHE_CAP;
        let waiting = if draws {
            self.push(key, DiagramEntryState::Pending);
            DiagramEntryState::Pending
        } else {
            DiagramEntryState::Deferred
        };
        (schedules, other_scale.unwrap_or(waiting), draws, dropped)
    }
}

pub(super) fn evict_inline_to_budget(max_bytes: usize, keep: DiagramId, cx: &mut App) {
    let dropped = {
        let mut cache = shared_cache();
        let before_last_frame = cache.frame - 1;
        cache.evict_before(before_last_frame, CACHE_CAP, max_bytes, Some(keep))
    };
    drop_all(dropped, cx);
}

pub fn diagram_cache_bytes() -> usize {
    shared_cache().total_bytes()
}

pub(super) fn inline_diagram_count() -> usize {
    shared_cache().entries.len()
}

pub fn known_diagram_size(source: &str, raw: bool, dark: bool) -> Option<(f32, f32)> {
    let known = shared_cache().measured_size((DiagramId::of(source, raw, dark).text, raw));
    known.or_else(|| raw.then(|| super::svg_natural_size(source)).flatten())
}

pub fn diagram_cache_memory_stat() -> sage_resource_monitor::OwnerMemoryStat {
    let cache = shared_cache();
    let inline_bytes: usize = cache.entries.iter().map(CachedEntry::bytes).sum();
    let pool_bytes = VIEWPORT_POOL_BYTES.load(Ordering::Relaxed);
    let pending = cache
        .entries
        .iter()
        .filter(|e| matches!(e.state, DiagramEntryState::Pending))
        .count();
    sage_resource_monitor::OwnerMemoryStat {
        owner_key: "mermaid.diagram_cache".to_owned(),
        class: sage_resource_monitor::OwnerRetentionClass::IntentionalWarmCache,
        live_bytes: inline_bytes.saturating_add(pool_bytes) as u64,
        live_count: cache.entries.len(),
        cap_bytes: Some(cache.max_bytes as u64),
        cap_count: Some(MAX_FRAME_CACHE_CAP),
        active_jobs: pending,
        active_subscriptions: 0,
    }
}

pub(super) fn retry_cached_diagram(key: DiagramCacheKey, cx: &mut App) {
    let dropped = shared_cache().retry(key);
    drop_all(dropped, cx);
}

pub(crate) fn cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    spec: DiagramRasterSpec,
    wb: &Entity<WorkbenchState>,
    cx: &mut App,
) -> DiagramEntryState {
    let key = make_diagram_cache_key(src, dark, raw, spec.scale_factor);
    let (schedules, shown, draws, dropped) = shared_cache().lookup_or_pend(key);
    drop_all(dropped, cx);
    if schedules {
        cx.defer(|cx| {
            let dropped = shared_cache().advance_frame();
            drop_all(dropped, cx);
        });
    }
    if draws {
        let (svg, src, wb) = (cx.svg_renderer(), src.to_owned(), wb.downgrade());
        cx.spawn(async move |cx| {
            let out = cx
                .background_spawn(async move {
                    rasterize_diagram_for_inline(&src, raw, dark, spec, &svg)
                })
                .await;
            if let Err(err) = &out {
                tracing::debug!(error = %err, "inline diagram raster failed");
            }
            cx.update(|cx| {
                let dropped = shared_cache().finish(key, out);
                drop_all(dropped, cx);
                wb.update(cx, |_, cx| cx.notify()).ok();
            });
        })
        .detach();
    }
    shown
}
