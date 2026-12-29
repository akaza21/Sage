use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{App, Entity, EntityId, RenderImage};
use sage_core::sync::lock;
use sage_domain::chat::WorkbenchWindowMode;

use super::card::{
    MAX_CACHE_BYTES, VIEWPORT_POOL_BYTES, diagram_cache_bytes, drop_all, evict_inline_to_budget,
};
use super::finished::DiagramId;
use super::normalize::{
    ViewportRasterPlan, ViewportRasterSpec, compute_diagram_display_layout,
    compute_viewport_raster_plan,
};
use super::raster::{CachedDiagram, ViewportDrawing, ViewportKey};
use super::viewport_raster::clear_parsed_svg_cache;
use super::zoom_pan::{ZoomPanState, artifact_stage_height, right_pane_stage_height};
use crate::state::{RightPaneLens, WorkbenchState};

const MAX_VIEWPORT_POOL_ENTRIES: usize = 4;
const MAX_OBSERVED_WORKBENCHES: usize = 8;

type StageKey = (DiagramId, ViewportKey);

struct StageRaster {
    stage_id: String,
    chat_id: Option<String>,
    last_frame: u64,
    requested: StageKey,
    drawn: Option<(StageKey, CachedDiagram)>,
    generation: Arc<AtomicU64>,
}

impl StageRaster {
    fn bytes(&self) -> usize {
        self.drawn.as_ref().map_or(0, |(_, d)| d.byte_size)
    }
}

struct ViewportRasterPool {
    entries: Vec<StageRaster>,
    last_generation: u64,
    frame: u64,
    advance_scheduled: bool,
    observed_workbenches: Vec<EntityId>,
}

static VIEWPORT_POOL: Mutex<ViewportRasterPool> = Mutex::new(ViewportRasterPool {
    entries: Vec::new(),
    last_generation: 0,
    frame: 1,
    advance_scheduled: false,
    observed_workbenches: Vec::new(),
});

impl ViewportRasterPool {
    fn total_bytes(&self) -> usize {
        self.entries.iter().map(StageRaster::bytes).sum()
    }

    fn share_bytes(&self) {
        VIEWPORT_POOL_BYTES.store(self.total_bytes(), Ordering::Release);
    }

    fn drop_where(&mut self, gone: impl Fn(&StageRaster) -> bool) -> Vec<Arc<RenderImage>> {
        let gone = self.entries.extract_if(.., |entry| gone(entry));
        let dropped = gone.filter_map(|entry| {
            entry.generation.store(u64::MAX, Ordering::Release);
            entry.drawn.map(|(_, diagram)| diagram.render_image)
        });
        let dropped = dropped.collect();
        self.share_bytes();
        dropped
    }

    fn make_room(&mut self, keep: &str, max_bytes: usize) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        while self.entries.len() > MAX_VIEWPORT_POOL_ENTRIES || self.total_bytes() > max_bytes {
            let other = self.entries.iter().find(|entry| entry.stage_id != keep);
            let Some(other) = other.map(|entry| entry.stage_id.clone()) else {
                break;
            };
            dropped.extend(self.drop_where(|entry| entry.stage_id == other));
        }
        dropped
    }
}

fn drop_where(gone: impl Fn(&StageRaster) -> bool, cx: &mut App) {
    let dropped = lock(&VIEWPORT_POOL).drop_where(gone);
    drop_all(dropped, cx);
}

pub(super) fn compute_artifact_stage_plan(
    vp: ZoomPanState,
    stage_w: f32,
    max_stage_h: f32,
    (w, h): (f32, f32),
    scale_factor: f32,
    fill_pane_height: bool,
) -> (ViewportRasterSpec, ViewportRasterPlan) {
    let stage = (stage_w, max_stage_h);
    let layout = compute_diagram_display_layout(w, h, stage, vp.fit_mode, vp.zoom);
    let stage_h = if fill_pane_height {
        right_pane_stage_height(layout.display_height, max_stage_h)
    } else {
        artifact_stage_height(layout.display_height, max_stage_h)
    };
    let spec = vp.raster_spec((stage_w, stage_h), scale_factor);
    (spec, compute_viewport_raster_plan(w, h, spec))
}

pub fn viewport_raster_pool_bytes() -> usize {
    lock(&VIEWPORT_POOL).total_bytes()
}

pub(super) fn release_viewport_raster(stage_id: &str, cx: &mut App) {
    drop_where(|entry| entry.stage_id == stage_id, cx);
}

pub fn release_all_viewport_rasters(cx: &mut App) {
    drop_where(|_| true, cx);
}

fn release_when_hidden(wb: &Entity<WorkbenchState>, cx: &mut App) {
    {
        let observed = &mut lock(&VIEWPORT_POOL).observed_workbenches;
        if observed.contains(&wb.entity_id()) {
            return;
        }
        if observed.len() >= MAX_OBSERVED_WORKBENCHES {
            observed.remove(0);
        }
        observed.push(wb.entity_id());
    }
    cx.observe(wb, |wb, cx| {
        let s = wb.read(cx);
        let shows_artifacts = s.window_mode == WorkbenchWindowMode::Agent
            && s.right_pane_open
            && s.right_pane_lens == RightPaneLens::Artifacts;
        let (chat, lightbox_open) = (s.active_chat_id.clone(), s.lightbox.is_some());
        drop_where(|entry| !shows_artifacts || entry.chat_id != chat, cx);
        if !lightbox_open && lock(&VIEWPORT_POOL).entries.is_empty() {
            clear_parsed_svg_cache();
        }
    })
    .detach();
}

pub struct ViewportRasterRequest<'a> {
    pub stage_id: &'a str,
    pub src: &'a str,
    pub raw: bool,
    pub dark: bool,
    pub spec: ViewportRasterSpec,
    pub plan: ViewportRasterPlan,
    pub discrete_click: bool,
}

pub fn viewport_raster_for_stage(
    req: ViewportRasterRequest<'_>,
    wb: &Entity<WorkbenchState>,
    on_ready: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) -> Option<CachedDiagram> {
    release_when_hidden(wb, cx);
    let id = DiagramId::of(req.src, req.raw, req.dark);
    let want = (id, ViewportKey::of(req.spec, req.plan));
    let chat_id = wb.read(cx).active_chat_id.clone();
    let mut pool = lock(&VIEWPORT_POOL);
    let schedules = !std::mem::replace(&mut pool.advance_scheduled, true);
    let dropped = pool.make_room(req.stage_id, MAX_CACHE_BYTES);
    let known = pool.entries.iter().position(|e| e.stage_id == req.stage_id);
    let known = known.map(|at| pool.entries.remove(at));
    let is_new = known.as_ref().is_none_or(|entry| entry.requested != want);
    let mut entry = known.unwrap_or_else(|| StageRaster {
        stage_id: req.stage_id.to_owned(),
        chat_id: None,
        last_frame: 0,
        requested: want,
        drawn: None,
        generation: Arc::default(),
    });
    entry.chat_id = chat_id;
    entry.last_frame = pool.frame;
    let drawn = entry.drawn.as_ref().filter(|(key, _)| key.0 == id);
    let is_drawn = drawn.is_some_and(|(key, _)| *key == want);
    let shown = drawn.map(|(_, diagram)| diagram.clone());
    let drawing = (is_new && !is_drawn).then(|| {
        pool.last_generation += 1;
        entry.requested = want;
        entry
            .generation
            .store(pool.last_generation, Ordering::Release);
        ViewportDrawing {
            source: req.src.to_owned(),
            id,
            spec: req.spec,
            waits: shown.is_some() && !req.discrete_click,
            generation: pool.last_generation,
            live_generation: Arc::clone(&entry.generation),
        }
    });
    pool.entries.push(entry);
    drop(pool);
    drop_all(dropped, cx);
    if schedules {
        cx.defer(|cx| {
            let finished = {
                let mut pool = lock(&VIEWPORT_POOL);
                pool.advance_scheduled = false;
                pool.frame += 1;
                pool.frame - 1
            };
            drop_where(|entry| entry.last_frame < finished, cx);
        });
    }
    if let Some(drawing) = drawing {
        let generation = drawing.generation;
        cx.spawn(async move |cx| {
            if let Some(diagram) = drawing.draw(cx).await {
                cx.update(|cx| {
                    if store(want, generation, diagram, cx) {
                        on_ready(cx);
                    }
                });
            }
        })
        .detach();
    }
    shown
}

fn store(want: StageKey, generation: u64, diagram: CachedDiagram, cx: &mut App) -> bool {
    let find = |pool: &ViewportRasterPool| {
        let mut entries = pool.entries.iter();
        entries.position(|entry| entry.generation.load(Ordering::Acquire) == generation)
    };
    let other_bytes = {
        let pool = lock(&VIEWPORT_POOL);
        let own = find(&pool).map_or(0, |at| pool.entries[at].bytes());
        pool.total_bytes() - own
    };
    let room = MAX_CACHE_BYTES.saturating_sub(other_bytes + diagram.byte_size);
    evict_inline_to_budget(room, want.0, cx);

    let mut pool = lock(&VIEWPORT_POOL);
    let room = MAX_CACHE_BYTES.checked_sub(diagram_cache_bytes() + diagram.byte_size);
    let place = room.and_then(|room| {
        let own = &pool.entries[find(&pool)?];
        Some((own.stage_id.clone(), room + own.bytes()))
    });
    let mut dropped = Vec::new();
    let mut stored = false;
    if let Some((stage_id, room)) = place {
        dropped = pool.make_room(&stage_id, room);
        stored = pool.total_bytes() <= room;
    }
    let unused = match find(&pool).filter(|_| stored) {
        Some(at) => pool.entries[at]
            .drawn
            .replace((want, diagram))
            .map(|(_, old)| old),
        None => Some(diagram),
    };
    pool.share_bytes();
    drop(pool);
    dropped.extend(unused.map(|diagram| diagram.render_image));
    drop_all(dropped, cx);
    stored
}
