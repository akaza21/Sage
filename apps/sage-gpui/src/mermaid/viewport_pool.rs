//! Bounded Artifact Pane transient viewport raster pool (`MAX_CACHE_BYTES = 32 MB`, max 4 stages)
//! with deterministic GPU atlas eviction on tab leave, close, mode switch, or chat switch.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, Entity, EntityId, RenderImage};
use sage_domain::chat::WorkbenchWindowMode;

use super::card::MAX_CACHE_BYTES;
use super::normalize::{
    ViewportRasterPlan, ViewportRasterSpec, compute_diagram_display_layout,
    compute_viewport_raster_plan,
};
use super::svg_safe::MAX_DISPLAY_H;
use super::viewport_raster::{
    CachedDiagram, ViewportStageKey, make_viewport_stage_key, rasterize_diagram_for_viewport,
    viewport_raster_debounce_ms,
};
use super::zoom_pan::ZoomPanState;
use crate::editor::image_tab::drop_render_image;
use crate::state::{RightPaneLens, WorkbenchState};

const MAX_VIEWPORT_POOL_ENTRIES: usize = 4;
const ARTIFACT_STAGE_PAD_PX: f32 = 12.0;

struct StageRasterEntry {
    stage_id: String,
    chat_id: Option<String>,
    key: Option<ViewportStageKey>,
    requested: Option<ViewportStageKey>,
    diagram: Option<CachedDiagram>,
    gen_id: u64,
    gen_live: Arc<AtomicU64>,
}

#[derive(Default)]
struct ViewportRasterPool {
    entries: VecDeque<StageRasterEntry>,
    total_bytes: usize,
    observed_wbs: Vec<EntityId>,
}

static VIEWPORT_POOL: OnceLock<Mutex<ViewportRasterPool>> = OnceLock::new();

fn viewport_pool() -> &'static Mutex<ViewportRasterPool> {
    VIEWPORT_POOL.get_or_init(|| Mutex::new(ViewportRasterPool::default()))
}

fn drop_images(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    for img in images {
        drop_render_image(img, cx);
    }
}

impl ViewportRasterPool {
    fn drain(entry: StageRasterEntry, total: &mut usize, dropped: &mut Vec<Arc<RenderImage>>) {
        entry.gen_live.store(u64::MAX, Ordering::Release);
        if let Some(d) = entry.diagram {
            *total = total.saturating_sub(d.byte_size);
            dropped.push(d.render_image);
        }
    }

    fn drain_where(&mut self, pred: impl Fn(&StageRasterEntry) -> bool) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if pred(&self.entries[i]) {
                if let Some(old) = self.entries.remove(i) {
                    Self::drain(old, &mut self.total_bytes, &mut dropped);
                }
            } else {
                i += 1;
            }
        }
        dropped
    }

    fn enforce_caps(&mut self, keep_id: &str, incoming: usize) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        while self.entries.len() > MAX_VIEWPORT_POOL_ENTRIES
            || self.total_bytes.saturating_add(incoming) > MAX_CACHE_BYTES
        {
            let Some(pos) = self.entries.iter().position(|e| e.stage_id != keep_id) else {
                break;
            };
            if let Some(old) = self.entries.remove(pos) {
                Self::drain(old, &mut self.total_bytes, &mut dropped);
            }
        }
        dropped
    }
}

/// Computes the Artifact Pane viewport spec and exact-DPI raster plan for a framed stage.
pub fn compute_artifact_stage_plan(
    vp: ZoomPanState,
    measured_w: Option<f32>,
    canvas_h: f32,
    col_w: f32,
    intrinsic: (f32, f32),
    scale_factor: f32,
) -> (ViewportRasterSpec, ViewportRasterPlan) {
    let max_stage_h = canvas_h.clamp(200.0, MAX_DISPLAY_H);
    let stage_w = measured_w
        .map(|w| w.max(184.0))
        .unwrap_or_else(|| col_w.max(480.0 + ARTIFACT_STAGE_PAD_PX * 2.0));
    let avail_w = (stage_w - ARTIFACT_STAGE_PAD_PX * 2.0).max(160.0);
    let avail_h = (max_stage_h - ARTIFACT_STAGE_PAD_PX * 2.0).max(96.0);
    let lay = compute_diagram_display_layout(
        intrinsic.0,
        intrinsic.1,
        avail_w,
        avail_h,
        vp.fit_mode,
        vp.zoom,
    );
    let stage_h = (lay.display_height + ARTIFACT_STAGE_PAD_PX * 2.0).clamp(120.0, max_stage_h);
    let vspec = ViewportRasterSpec {
        stage_w,
        stage_h,
        fit_mode: vp.fit_mode,
        zoom: vp.zoom,
        pan_x: vp.pan_x,
        pan_y: vp.pan_y,
        scale_factor,
    };
    let plan = compute_viewport_raster_plan(intrinsic.0, intrinsic.1, vspec);
    (vspec, plan)
}

/// Returns total transient VRAM bytes held by active Artifact Pane viewport rasters.
pub fn viewport_raster_pool_bytes() -> usize {
    viewport_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .total_bytes
}

/// Drops the transient viewport raster for `stage_id` from GPUI's atlas immediately.
pub fn release_viewport_raster(stage_id: &str, cx: &mut App) {
    let dropped = viewport_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain_where(|e| e.stage_id == stage_id);
    drop_images(dropped, cx);
}

/// Drops all transient Artifact Pane viewport rasters (tab leave/close, mode or chat switch).
pub fn release_all_viewport_rasters(cx: &mut App) {
    let dropped = viewport_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain_where(|_| true);
    drop_images(dropped, cx);
}

fn ensure_wb_cleanup_observer(wb: &Entity<WorkbenchState>, cx: &mut App) {
    let wb_id = wb.entity_id();
    let attach = {
        let mut pool = viewport_pool().lock().unwrap_or_else(|e| e.into_inner());
        if pool.observed_wbs.contains(&wb_id) {
            false
        } else {
            if pool.observed_wbs.len() >= 8 {
                pool.observed_wbs.remove(0);
            }
            pool.observed_wbs.push(wb_id);
            true
        }
    };
    if !attach {
        return;
    }
    cx.observe(wb, |wb, cx| {
        let (keep, chat) = {
            let s = wb.read(cx);
            (
                s.window_mode == WorkbenchWindowMode::Agent
                    && s.right_pane_open
                    && s.right_pane_lens == RightPaneLens::Artifacts,
                s.active_chat_id.clone(),
            )
        };
        let dropped = viewport_pool()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_where(|e| !keep || e.chat_id != chat);
        drop_images(dropped, cx);
    })
    .detach();
}

/// Parameters for requesting or fetching a framed Artifact Pane viewport raster.
pub struct ViewportRasterRequest<'a> {
    pub stage_id: &'a str,
    pub src: &'a str,
    pub raw: bool,
    pub dark: bool,
    pub spec: ViewportRasterSpec,
    pub plan: ViewportRasterPlan,
    pub discrete_click: bool,
}

/// Requests or returns the exact viewport-sized raster for a framed Artifact Pane stage.
pub fn viewport_raster_for_stage(
    req: ViewportRasterRequest<'_>,
    wb: &Entity<WorkbenchState>,
    on_ready: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) -> Option<CachedDiagram> {
    let ViewportRasterRequest {
        stage_id,
        src,
        raw,
        dark,
        spec,
        plan,
        discrete_click,
    } = req;
    ensure_wb_cleanup_observer(wb, cx);
    let theme_fp = if raw {
        0
    } else {
        crate::theme::active_diagram_theme_fingerprint(dark)
    };
    let want = make_viewport_stage_key(src, raw, dark, theme_fp, spec, plan);
    let active_chat = wb.read(cx).active_chat_id.clone();
    let (cached, spawn_args, dropped) = {
        let mut pool = viewport_pool().lock().unwrap_or_else(|e| e.into_inner());
        let dropped = pool.enforce_caps(stage_id, 0);
        let mut entry = pool
            .entries
            .iter()
            .position(|e| e.stage_id == stage_id)
            .and_then(|i| pool.entries.remove(i))
            .unwrap_or_else(|| StageRasterEntry {
                stage_id: stage_id.to_owned(),
                chat_id: active_chat.clone(),
                key: None,
                requested: None,
                diagram: None,
                gen_id: 0,
                gen_live: Arc::new(AtomicU64::new(0)),
            });
        entry.chat_id = active_chat;
        let same = entry
            .key
            .is_some_and(|k| (k.0, k.1, k.2, k.3, k.4) == (want.0, want.1, want.2, want.3, want.4));
        let cached = same.then(|| entry.diagram.clone()).flatten();
        let spawn =
            if !(entry.key == Some(want) && cached.is_some()) && entry.requested != Some(want) {
                entry.gen_id = entry.gen_id.wrapping_add(1);
                entry.gen_live.store(entry.gen_id, Ordering::Release);
                entry.requested = Some(want);
                Some((
                    entry.gen_id,
                    entry.gen_live.clone(),
                    viewport_raster_debounce_ms(same, discrete_click),
                ))
            } else {
                None
            };
        pool.entries.push_back(entry);
        (cached, spawn, dropped)
    };
    drop_images(dropped, cx);
    if let Some((my_gen, gen_live, debounce_ms)) = spawn_args {
        let (svg, owned_src, owned_id) = (cx.svg_renderer(), src.to_owned(), stage_id.to_owned());
        cx.spawn(async move |cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(debounce_ms))
                    .await;
                if gen_live.load(Ordering::Acquire) != my_gen {
                    return;
                }
            }
            let gen_bg = gen_live.clone();
            let rendered = cx
                .background_executor()
                .spawn(async move {
                    if gen_bg.load(Ordering::Acquire) != my_gen {
                        return Ok(None);
                    }
                    rasterize_diagram_for_viewport(&owned_src, raw, dark, spec, &svg).map(Some)
                })
                .await;
            if let Ok(Some(diagram)) = rendered {
                cx.update(|cx| {
                    let mut dropped = Vec::new();
                    let applied = {
                        let mut pool = viewport_pool().lock().unwrap_or_else(|e| e.into_inner());
                        let mut ok = false;
                        if let Some(pos) = pool.entries.iter().position(|e| e.stage_id == owned_id)
                            && pool.entries[pos].gen_id == my_gen
                            && diagram.byte_size <= MAX_CACHE_BYTES
                        {
                            let mut entry = pool.entries.remove(pos).unwrap();
                            if let Some(old) = entry.diagram.take() {
                                pool.total_bytes = pool.total_bytes.saturating_sub(old.byte_size);
                                dropped.push(old.render_image);
                            }
                            dropped.extend(pool.enforce_caps(&owned_id, diagram.byte_size));
                            if pool.total_bytes.saturating_add(diagram.byte_size) <= MAX_CACHE_BYTES
                            {
                                pool.total_bytes =
                                    pool.total_bytes.saturating_add(diagram.byte_size);
                                entry.key = Some(want);
                                entry.diagram = Some(diagram);
                                ok = true;
                            } else {
                                dropped.push(diagram.render_image);
                            }
                            pool.entries.push_back(entry);
                        } else {
                            dropped.push(diagram.render_image);
                        }
                        ok
                    };
                    drop_images(dropped, cx);
                    if applied {
                        on_ready(cx);
                    }
                });
            }
        })
        .detach();
    }
    cached
}
