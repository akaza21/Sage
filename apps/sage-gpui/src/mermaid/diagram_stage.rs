//! Artifact-pane diagram zoom stage wrapper locking painted dimensions to exact 1:1 device pixels.

use gpui::{AnyElement, App, Entity, ImageSource};

use super::normalize::ViewportRasterPlan;
use super::raster::CachedDiagram;
use super::text_overlay::{ViewportImageCrop, render_image_with_optional_overlay};
use super::zoom_stage::{STAGE_FIT_PAD_PX, ZoomStageOptions, ZoomStageState, render_zoom_stage};
use crate::theme::SagePalette;

/// Layout parameters for rendering a framed Artifact Pane diagram zoom stage.
pub(super) struct ArtifactZoomStageSpec {
    pub vspec: super::normalize::ViewportRasterSpec,
    pub plan: ViewportRasterPlan,
    pub max_stage_h: f32,
}

/// Renders a framed interactive zoom/pan stage for an Artifact-pane diagram entry, sizing the
/// painted image box to `(plan.display_w, plan.display_h)` for exact 1:1 device-pixel lock.
pub(super) fn render_diagram_zoom_stage(
    id: &str,
    entry: CachedDiagram,
    stage: ArtifactZoomStageSpec,
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let ArtifactZoomStageSpec {
        vspec,
        plan,
        max_stage_h,
    } = stage;
    let sz = entry.render_image.size(0);
    let crop = entry.crop.map(|rect| ViewportImageCrop {
        rect,
        effective_scale: plan.shown_scale,
        scale_factor: vspec.scale_factor,
        img_px: (sz.width.0, sz.height.0),
    });
    let pic = render_image_with_optional_overlay(
        format!("{id}-stage-img"),
        ImageSource::Render(entry.render_image),
        (plan.display_w, plan.display_h),
        crop,
        entry.text_overlay.map(|ov| (ov, plan.bold_small_text)),
    );
    render_zoom_stage(
        ZoomStageOptions {
            id: id.to_owned(),
            fixed_height_px: Some(vspec.stage_h),
            max_stage_height_px: Some(max_stage_h),
            base_size: (entry.width.max(1.0), entry.height.max(1.0)),
            default_viewport: (vspec.stage_w, vspec.stage_h),
            show_floating_controls: true,
            fit_padding_px: STAGE_FIT_PAD_PX,
            effective_scale: Some(plan.shown_scale),
            hit_index: entry.hit_index,
        },
        stage_state,
        pic,
        None,
        p,
        cx,
    )
}
