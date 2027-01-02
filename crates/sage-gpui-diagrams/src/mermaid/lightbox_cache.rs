//! Lightbox diagram metadata, hi-res raster cache global, and `DiagramCacheHooks` registration.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::{App, Entity, Global};

use sage_gpui_core::image_helpers::drop_render_image;
use sage_gpui_core::state::{DiagramCacheHooks, LightboxImageItem, WorkbenchState};

use super::hit_index::DiagramHitIndex;
use super::{
    CachedDiagram, DiagramId, DiagramTextOverlay, LIGHTBOX_STAGE_ID, LightboxRasterRequest,
    ViewportKey, ViewportRasterSpec, clear_parsed_svg_cache, release_viewport_raster,
    request_lightbox_viewport_raster, viewport_raster_pool_bytes,
};

#[derive(Debug, Clone, Default)]
pub struct LightboxDiagramExtras {
    pub text_overlay: Option<Arc<DiagramTextOverlay>>,
    pub hit_index: Option<Arc<DiagramHitIndex>>,
}

pub fn pack_lightbox_diagram_extras(
    text_overlay: Option<Arc<DiagramTextOverlay>>,
    hit_index: Option<Arc<DiagramHitIndex>>,
) -> Option<Arc<dyn Any + Send + Sync>> {
    if text_overlay.is_none() && hit_index.is_none() {
        return None;
    }
    Some(Arc::new(LightboxDiagramExtras {
        text_overlay,
        hit_index,
    }))
}

pub fn lightbox_diagram_extras(item: &LightboxImageItem) -> Option<&LightboxDiagramExtras> {
    item.diagram_extras
        .as_deref()
        .and_then(|extras| extras.downcast_ref::<LightboxDiagramExtras>())
}

pub type LightboxHiResKey = (usize, DiagramId, ViewportKey);

/// Cached hi-res raster for the currently displayed Lightbox diagram (`O1`).
#[derive(Debug, Clone)]
pub struct LightboxHiResDiagram {
    pub key: LightboxHiResKey,
    pub diagram: CachedDiagram,
}

static NEXT_LIGHTBOX_STAGE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct LightboxHiResCache {
    pub current: Option<LightboxHiResDiagram>,
    stage_id: String,
}

impl Default for LightboxHiResCache {
    fn default() -> Self {
        let id = NEXT_LIGHTBOX_STAGE_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            current: None,
            stage_id: format!("{LIGHTBOX_STAGE_ID}-{id}"),
        }
    }
}

impl Global for LightboxHiResCache {}

fn on_lightbox_forget(cx: &mut App) {
    let (stage_id, old) = if cx.has_global::<LightboxHiResCache>() {
        let cache = cx.global_mut::<LightboxHiResCache>();
        (Some(cache.stage_id.clone()), cache.current.take())
    } else {
        (None, None)
    };
    if let Some(stage_id) = stage_id {
        release_viewport_raster(&stage_id, cx);
    }
    if let Some(old) = old {
        drop_render_image(old.diagram.render_image, cx);
    }
}

fn on_lightbox_close(_cx: &mut App) {
    if viewport_raster_pool_bytes() == 0 {
        clear_parsed_svg_cache();
    }
}

pub fn install_diagram_cache_hooks(cx: &mut App) {
    if !cx.has_global::<DiagramCacheHooks>() {
        cx.set_global(DiagramCacheHooks {
            on_lightbox_forget,
            on_lightbox_close,
        });
    }
}

pub fn current_lightbox_hi_res(cx: &App) -> Option<&LightboxHiResDiagram> {
    cx.try_global::<LightboxHiResCache>()
        .and_then(|cache| cache.current.as_ref())
}

pub fn set_lightbox_hi_res(
    state: &Entity<WorkbenchState>,
    drawn: LightboxHiResDiagram,
    cx: &mut App,
) {
    install_diagram_cache_hooks(cx);
    if state.read(cx).lightbox.is_none() {
        drop_render_image(drawn.diagram.render_image, cx);
        return;
    }
    let incoming = Arc::clone(&drawn.diagram.render_image);
    let old = cx
        .default_global::<LightboxHiResCache>()
        .current
        .replace(drawn);
    if let Some(old) = old
        && !Arc::ptr_eq(&old.diagram.render_image, &incoming)
    {
        drop_render_image(old.diagram.render_image, cx);
    }
    state.update(cx, |_, cx| cx.notify());
}

pub fn request_lightbox_hi_res(
    state: &Entity<WorkbenchState>,
    key: LightboxHiResKey,
    spec: ViewportRasterSpec,
    waits: bool,
    cx: &mut App,
) {
    install_diagram_cache_hooks(cx);
    let stage_id = cx.default_global::<LightboxHiResCache>().stage_id.clone();
    let (source, expected_gen) = {
        let Some(lb) = &state.read(cx).lightbox else {
            return;
        };
        let Some((source, _)) = lb.images.get(key.0).and_then(|i| i.diagram_source.clone()) else {
            return;
        };
        let generation = lb.hi_res_gen_live.fetch_add(1, Ordering::AcqRel) + 1;
        (source, generation)
    };
    let expected_index = key.0;
    let weak = state.downgrade();
    let sync_hit = request_lightbox_viewport_raster(
        LightboxRasterRequest {
            stage_id: &stage_id,
            src: &source,
            id: key.1,
            viewport_key: key.2,
            spec,
            waits,
        },
        move |diagram, cx| {
            let shows = LightboxHiResDiagram { key, diagram };
            let Some(entity) = weak.upgrade() else {
                drop_render_image(shows.diagram.render_image, cx);
                return;
            };
            let valid = entity.read(cx).lightbox.as_ref().is_some_and(|lb| {
                lb.active_index == expected_index
                    && lb.hi_res_gen_live.load(Ordering::Acquire) == expected_gen
            });
            if valid {
                set_lightbox_hi_res(&entity, shows, cx);
            } else {
                drop_render_image(shows.diagram.render_image, cx);
            }
        },
        cx,
    );
    if let Some(diagram) = sync_hit {
        set_lightbox_hi_res(state, LightboxHiResDiagram { key, diagram }, cx);
    }
}
