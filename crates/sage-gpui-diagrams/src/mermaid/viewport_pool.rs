mod stats;
mod worker;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{App, Entity, EntityId, RenderImage};
use sage_core::sync::lock;
use sage_domain::chat::WorkbenchWindowMode;

pub use self::stats::{
    RasterMemoryStats, reset_viewport_raster_counters, viewport_raster_memory_stat,
    viewport_raster_memory_stats,
};
use self::worker::drive_stage_worker;
use super::card::{MAX_CACHE_BYTES, VIEWPORT_POOL_BYTES, drop_all};
use super::finished::DiagramId;
use super::normalize::{
    ViewportRasterPlan, ViewportRasterSpec, compute_diagram_display_layout,
    compute_viewport_raster_plan,
};
use super::raster::{CachedDiagram, ViewportKey};
use super::viewport_raster::clear_parsed_svg_cache;
use super::zoom_pan::{ZoomPanState, stage_height};
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};

pub const LIGHTBOX_STAGE_ID: &str = "lightbox-stage";
const MAX_VIEWPORT_POOL_ENTRIES: usize = 4;
const MAX_OBSERVED_WORKBENCHES: usize = 8;

type StageKey = (DiagramId, ViewportKey);
type ReadyCallback = Box<dyn FnOnce(CachedDiagram, &mut App) + Send + 'static>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum StageOwner {
    Artifact { chat_id: Option<String> },
    Lightbox,
}

struct PendingViewportJob {
    want: StageKey,
    source: String,
    spec: ViewportRasterSpec,
    waits: bool,
    generation: u64,
    on_ready: ReadyCallback,
}

struct StageRaster {
    stage_id: String,
    owner: StageOwner,
    last_frame: u64,
    requested: StageKey,
    drawn: Option<(StageKey, CachedDiagram)>,
    generation: Arc<AtomicU64>,
    in_flight: bool,
    replacement: Option<PendingViewportJob>,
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
    jobs_started: u64,
    jobs_replaced: u64,
    jobs_cancelled: u64,
    stale_installs_prevented: u64,
}

static VIEWPORT_POOL: Mutex<ViewportRasterPool> = Mutex::new(ViewportRasterPool {
    entries: Vec::new(),
    last_generation: 0,
    frame: 1,
    advance_scheduled: false,
    observed_workbenches: Vec::new(),
    jobs_started: 0,
    jobs_replaced: 0,
    jobs_cancelled: 0,
    stale_installs_prevented: 0,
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
        let dropped = gone.filter_map(|mut entry| {
            entry.generation.store(u64::MAX, Ordering::Release);
            entry.replacement = None;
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
    heights: (f32, f32),
    (w, h): (f32, f32),
    scale_factor: f32,
) -> (ViewportRasterSpec, ViewportRasterPlan) {
    let stage = (stage_w, heights.1);
    let layout = compute_diagram_display_layout(w, h, stage, vp.fit_mode, vp.zoom);
    let stage_h = stage_height(layout.display_height, heights);
    let spec = vp.raster_spec((stage_w, stage_h), scale_factor);
    (spec, compute_viewport_raster_plan(w, h, spec))
}

pub fn viewport_raster_pool_bytes() -> usize {
    lock(&VIEWPORT_POOL).total_bytes()
}

pub fn release_viewport_raster(stage_id: &str, cx: &mut App) {
    drop_where(|entry| entry.stage_id == stage_id, cx);
}

pub(super) fn release_artifact_viewport_rasters(cx: &mut App) {
    drop_where(
        |entry| matches!(entry.owner, StageOwner::Artifact { .. }),
        cx,
    );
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
        drop_where(
            |entry| match &entry.owner {
                StageOwner::Artifact { chat_id } => !shows_artifacts || chat_id != &chat,
                StageOwner::Lightbox => !lightbox_open,
            },
            cx,
        );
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

struct StageScheduleParams<'a> {
    stage_id: &'a str,
    owner: StageOwner,
    src: &'a str,
    want: StageKey,
    spec: ViewportRasterSpec,
    explicit_waits: Option<bool>,
    wb: Option<&'a Entity<WorkbenchState>>,
    on_ready: ReadyCallback,
}

pub fn viewport_raster_for_stage(
    req: ViewportRasterRequest<'_>,
    wb: &Entity<WorkbenchState>,
    on_ready: impl FnOnce(&mut App) + Send + 'static,
    cx: &mut App,
) -> Option<CachedDiagram> {
    let owner = StageOwner::Artifact {
        chat_id: wb.read(cx).active_chat_id.clone(),
    };
    let id = DiagramId::of(req.src, req.raw, req.dark);
    let want = (id, ViewportKey::of(req.spec, req.plan));
    schedule_stage_raster(
        StageScheduleParams {
            stage_id: req.stage_id,
            owner,
            src: req.src,
            want,
            spec: req.spec,
            explicit_waits: Some(!req.discrete_click),
            wb: Some(wb),
            on_ready: Box::new(move |_diagram, cx| on_ready(cx)),
        },
        cx,
    )
}

pub struct LightboxRasterRequest<'a> {
    pub stage_id: &'a str,
    pub src: &'a str,
    pub id: DiagramId,
    pub viewport_key: ViewportKey,
    pub spec: ViewportRasterSpec,
    pub waits: bool,
}

pub fn request_lightbox_viewport_raster(
    req: LightboxRasterRequest<'_>,
    on_ready: impl FnOnce(CachedDiagram, &mut App) + Send + 'static,
    cx: &mut App,
) -> Option<CachedDiagram> {
    schedule_stage_raster(
        StageScheduleParams {
            stage_id: req.stage_id,
            owner: StageOwner::Lightbox,
            src: req.src,
            want: (req.id, req.viewport_key),
            spec: req.spec,
            explicit_waits: Some(req.waits),
            wb: None,
            on_ready: Box::new(on_ready),
        },
        cx,
    )
}

fn schedule_stage_raster(params: StageScheduleParams<'_>, cx: &mut App) -> Option<CachedDiagram> {
    let StageScheduleParams {
        stage_id,
        owner,
        src,
        want,
        spec,
        explicit_waits,
        wb,
        on_ready,
    } = params;
    if let Some(wb) = wb {
        release_when_hidden(wb, cx);
    }
    let is_artifact = matches!(owner, StageOwner::Artifact { .. });
    let mut pool = lock(&VIEWPORT_POOL);
    let schedules = is_artifact && !std::mem::replace(&mut pool.advance_scheduled, true);
    let dropped = pool.make_room(stage_id, MAX_CACHE_BYTES);
    let known = pool.entries.iter().position(|e| e.stage_id == stage_id);
    let known = known.map(|at| pool.entries.remove(at));
    let is_new = known.as_ref().is_none_or(|entry| entry.requested != want);
    let mut entry = known.unwrap_or_else(|| StageRaster {
        stage_id: stage_id.to_owned(),
        owner: owner.clone(),
        last_frame: 0,
        requested: want,
        drawn: None,
        generation: Arc::default(),
        in_flight: false,
        replacement: None,
    });
    entry.owner = owner;
    entry.last_frame = pool.frame;
    let drawn = entry.drawn.as_ref().filter(|(key, _)| key.0 == want.0);
    let is_drawn = drawn.is_some_and(|(key, _)| *key == want);
    let shown = drawn.map(|(_, diagram)| diagram.clone());
    let mut spawn_job: Option<(PendingViewportJob, Arc<AtomicU64>)> = None;
    if is_new && !is_drawn {
        pool.last_generation += 1;
        let generation = pool.last_generation;
        entry.requested = want;
        entry.generation.store(generation, Ordering::Release);
        let waits = match explicit_waits {
            Some(flag) if is_artifact => shown.is_some() && flag,
            Some(flag) => flag,
            None => shown.is_some(),
        };
        let job = PendingViewportJob {
            want,
            source: src.to_owned(),
            spec,
            waits,
            generation,
            on_ready,
        };
        if entry.in_flight {
            if entry.replacement.replace(job).is_some() {
                pool.jobs_replaced = pool.jobs_replaced.saturating_add(1);
            }
        } else {
            entry.in_flight = true;
            pool.jobs_started = pool.jobs_started.saturating_add(1);
            spawn_job = Some((job, Arc::clone(&entry.generation)));
        }
    }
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
            drop_where(
                |entry| {
                    matches!(entry.owner, StageOwner::Artifact { .. })
                        && entry.last_frame < finished
                },
                cx,
            );
        });
    }
    if let Some((first_job, live_generation)) = spawn_job {
        drive_stage_worker(stage_id.to_owned(), first_job, live_generation, cx);
    }
    shown
}
