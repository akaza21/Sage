//! Lightbox diagram metadata, hi-res raster cache global, and `DiagramCacheHooks` registration.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::{App, Entity, Global};

use sage_gpui_core::image_helpers::drop_render_image;
use sage_gpui_core::state::{DiagramCacheHooks, LightboxImageItem, WorkbenchState};

use super::hit_index::DiagramHitIndex;
use super::{
    CachedDiagram, DiagramId, DiagramTextOverlay, ViewportDrawing, ViewportKey, ViewportRasterSpec,
    clear_parsed_svg_cache, viewport_raster_pool_bytes,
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

#[derive(Default)]
pub struct LightboxHiResCache {
    pub current: Option<LightboxHiResDiagram>,
}

impl Global for LightboxHiResCache {}

fn on_lightbox_forget(cx: &mut App) {
    let old = cx
        .has_global::<LightboxHiResCache>()
        .then(|| cx.global_mut::<LightboxHiResCache>().current.take())
        .flatten();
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
    let old = cx
        .default_global::<LightboxHiResCache>()
        .current
        .replace(drawn);
    if let Some(old) = old {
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
    let (source, generation, live_generation) = {
        let Some(lb) = &state.read(cx).lightbox else {
            return;
        };
        let Some((source, _)) = lb.images.get(key.0).and_then(|i| i.diagram_source.clone()) else {
            return;
        };
        let generation = lb.hi_res_gen_live.fetch_add(1, Ordering::AcqRel) + 1;
        (source, generation, Arc::clone(&lb.hi_res_gen_live))
    };
    let drawing = ViewportDrawing {
        source,
        id: key.1,
        spec,
        waits,
        generation,
        live_generation: Arc::clone(&live_generation),
    };
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        if let Some(diagram) = drawing.draw(cx).await {
            let shows = LightboxHiResDiagram { key, diagram };
            cx.update(|cx| {
                if live_generation.load(Ordering::Acquire) == generation
                    && let Some(ent) = weak.upgrade()
                {
                    set_lightbox_hi_res(&ent, shows, cx);
                } else {
                    drop_render_image(shows.diagram.render_image, cx);
                }
            });
        }
    })
    .detach();
}
