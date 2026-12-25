//! Native GPUI `TextSystem` (DirectWrite ClearType / CoreText) `<text>` overlay canvas painter
//! and unified image+overlay box builder shared across Inline Chat, Artifact Pane, and Lightbox.

use std::sync::Arc;

use gpui::{
    AnyElement, Font, FontStyle, FontWeight, ImageSource, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, SharedString, Styled as _, StyledImage as _, TextAlign, TextRun,
    canvas, div, img, point, px,
};

use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::text_extract::{
    DiagramTextOverlay, MAX_NATIVE_TEXT_RUNS, NATIVE_TEXT_MIN_CSS_PX, TextAnchor, TextBaseline,
};
use crate::theme::UI_FONT_FAMILY;

const CULL_MARGIN_PX: f32 = 24.0;
const MIN_PAINT_FONT_PX: f32 = 1.0;

/// Cropped viewport image placement metadata used when rendering zoomed rasters past pixel caps.
#[derive(Debug, Clone, Copy)]
pub struct ViewportImageCrop {
    pub rect: (f32, f32, f32, f32),
    pub effective_scale: f32,
    pub scale_factor: f32,
    pub img_px: (i32, i32),
}

/// Returns `true` when native GPUI text overlay should paint for a non-raw Mermaid diagram.
pub fn should_use_native_text_overlay(raw: bool, shown_scale: f32, run_count: usize) -> bool {
    !raw && run_count > 0
        && run_count <= MAX_NATIVE_TEXT_RUNS
        && shown_scale.is_finite()
        && (shown_scale * DIAGRAM_NATURAL_FONT_PX) >= NATIVE_TEXT_MIN_CSS_PX
}

/// Computes the quarter-pixel quantized screen font size proportional to `scale_y` (`DF2-1`).
/// Never inflates above `svg_font_size * scale_y`, and returns `None` below `1.0 px`.
pub(super) fn compute_overlay_font_px(svg_font_size: f32, scale_y: f32) -> Option<f32> {
    let raw = svg_font_size * scale_y;
    if !raw.is_finite() || raw < MIN_PAINT_FONT_PX {
        return None;
    }
    Some((raw * 4.0).floor() / 4.0)
}

/// Resolves native GPUI font weight preserving visual hierarchy (`500 < 600 < 700+`) and
/// stepping every tier up one notch when `bold_small_text` is active (`DF2-5`).
pub(super) fn resolve_overlay_font_weight(run_weight: u16, bold_small_text: bool) -> FontWeight {
    if bold_small_text {
        if run_weight >= 700 {
            FontWeight::EXTRA_BOLD
        } else if run_weight >= 600 {
            FontWeight::BOLD
        } else if run_weight >= 500 {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        }
    } else if run_weight >= 700 {
        FontWeight::BOLD
    } else if run_weight >= 600 {
        FontWeight::SEMIBOLD
    } else if run_weight >= 500 {
        FontWeight::MEDIUM
    } else {
        FontWeight::NORMAL
    }
}

/// Maps an SVG viewBox user-space point `(ux, uy)` (including negative viewBox origins)
/// into painted GPUI box coordinates.
pub(super) fn map_svg_point_to_box(
    ux: f32,
    uy: f32,
    viewbox: (f32, f32, f32, f32),
    box_origin: (f32, f32),
    box_size: (f32, f32),
) -> (f32, f32) {
    let (vb_x, vb_y, vb_w, vb_h) = viewbox;
    let sx = box_origin.0 + ((ux - vb_x) / vb_w.max(1.0)) * box_size.0;
    let sy = box_origin.1 + ((uy - vb_y) / vb_h.max(1.0)) * box_size.1;
    (sx, sy)
}

/// Computes the top-left GPUI `ShapedLine::paint` origin locked to `line_height = ascent + descent`
/// (where `padding_top == 0` so the alphabetic baseline lands at `origin.y + ascent`).
pub(super) fn compute_run_paint_origin(
    anchor: TextAnchor,
    baseline: TextBaseline,
    sx: f32,
    sy: f32,
    width: f32,
    ascent: f32,
    descent: f32,
) -> (f32, f32) {
    let ox = match anchor {
        TextAnchor::Start => sx,
        TextAnchor::Middle => sx - width * 0.5,
        TextAnchor::End => sx - width,
    };
    let oy = match baseline {
        TextBaseline::Alphabetic => sy - ascent,
        TextBaseline::Middle | TextBaseline::Central => sy - (ascent + descent) * 0.5,
        TextBaseline::Hanging => sy,
    };
    (ox, oy)
}

/// Computes exact CSS `(left, top, width, height)` for a cropped viewport raster overlay,
/// locking to `(img_px / scale_factor)` whenever the crop was not area-clamped.
pub(super) fn cropped_image_display_box(
    crop: (f32, f32, f32, f32),
    effective_scale: f32,
    scale_factor: f32,
    img_px: (i32, i32),
) -> (f32, f32, f32, f32) {
    let (cx0, cy0, cw, ch) = crop;
    let dpr = scale_factor.clamp(1.0, 3.0);
    let (tw, th) = (
        (cw * effective_scale).max(1.0),
        (ch * effective_scale).max(1.0),
    );
    let (ew, eh) = (
        (tw * dpr).round().max(1.0) as i32,
        (th * dpr).round().max(1.0) as i32,
    );
    let w = if img_px.0 == ew {
        img_px.0 as f32 / dpr
    } else {
        tw
    };
    let h = if img_px.1 == eh {
        img_px.1 as f32 / dpr
    } else {
        th
    };
    (cx0 * effective_scale, cy0 * effective_scale, w, h)
}

/// Paints extracted Mermaid text runs via GPUI's native DirectWrite / CoreText `TextSystem`
/// aligned 1:1 to the parent `(display_w, display_h)` diagram box.
pub(super) fn render_native_text_overlay(
    overlay: Arc<DiagramTextOverlay>,
    bold_small_text: bool,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (vb_x, vb_y, vb_w, vb_h) = overlay.viewbox;
            let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if bw <= 0.5 || bh <= 0.5 || vb_w <= 0.0 || vb_h <= 0.0 {
                return;
            }
            let box_origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let box_size = (bw, bh);
            let (scale_x, scale_y) = (bw / vb_w.max(1.0), bh / vb_h.max(1.0));
            let clip = window.content_mask().bounds;
            let (cull_min_x, cull_max_x) = (
                f32::from(clip.origin.x) - CULL_MARGIN_PX,
                f32::from(clip.origin.x) + f32::from(clip.size.width) + CULL_MARGIN_PX,
            );
            let (cull_min_y, cull_max_y) = (
                f32::from(clip.origin.y) - CULL_MARGIN_PX,
                f32::from(clip.origin.y) + f32::from(clip.size.height) + CULL_MARGIN_PX,
            );

            for run in &overlay.runs {
                let Some(font_px) = compute_overlay_font_px(run.font_size, scale_y) else {
                    continue;
                };
                let (sx, sy) = map_svg_point_to_box(
                    run.x,
                    run.y,
                    (vb_x, vb_y, vb_w, vb_h),
                    box_origin,
                    box_size,
                );
                let est_w = (run.text.len() as f32 * font_px * 0.75).max(font_px * 2.0);
                let (run_min_x, run_max_x) = match run.anchor {
                    TextAnchor::Start => (sx, sx + est_w),
                    TextAnchor::Middle => (sx - est_w * 0.5, sx + est_w * 0.5),
                    TextAnchor::End => (sx - est_w, sx),
                };
                if run_max_x < cull_min_x
                    || run_min_x > cull_max_x
                    || sy + font_px * 1.5 < cull_min_y
                    || sy - font_px * 1.5 > cull_max_y
                {
                    continue;
                }

                let font = Font {
                    family: SharedString::from(UI_FONT_FAMILY),
                    weight: resolve_overlay_font_weight(run.font_weight, bold_small_text),
                    style: if run.italic {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    },
                    ..Font::default()
                };
                let make_run = |f: Font| TextRun {
                    len: run.text.len(),
                    font: f,
                    color: run.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let mut shaped = window.text_system().shape_line(
                    run.text.clone(),
                    px(font_px),
                    &[make_run(font.clone())],
                    None,
                );
                if let Some(max_w_svg) = run.max_width_svg {
                    let max_w_px = (max_w_svg * scale_x).max(4.0);
                    let shaped_w = f32::from(shaped.width);
                    if shaped_w > max_w_px && shaped_w > 0.0 {
                        let clamped_px = ((font_px * (max_w_px / shaped_w)) * 4.0).floor() / 4.0;
                        if clamped_px < MIN_PAINT_FONT_PX {
                            continue;
                        }
                        if (font_px - clamped_px) >= 0.25 {
                            shaped = window.text_system().shape_line(
                                run.text.clone(),
                                px(clamped_px),
                                &[make_run(font)],
                                None,
                            );
                        }
                    }
                }
                let (ascent, descent) = (f32::from(shaped.ascent), f32::from(shaped.descent));
                let (ox, oy) = compute_run_paint_origin(
                    run.anchor,
                    run.baseline,
                    sx,
                    sy,
                    f32::from(shaped.width),
                    ascent,
                    descent,
                );
                let _ = shaped.paint(
                    point(px(ox), px(oy)),
                    px((ascent + descent).max(1.0)),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Paints an exact-DPI or visible-region-cropped diagram image inside `(display_w, display_h)`
/// with an optional atomic native GPUI text overlay (`absolute().inset_0()`).
pub fn render_image_with_optional_overlay(
    debug_id: String,
    src: ImageSource,
    display_size: (f32, f32),
    crop: Option<ViewportImageCrop>,
    overlay: Option<(Arc<DiagramTextOverlay>, bool)>,
) -> AnyElement {
    if crop.is_none() && overlay.is_none() {
        return img(src)
            .debug_selector(move || debug_id.clone())
            .w(px(display_size.0))
            .h(px(display_size.1))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }
    let image_el: AnyElement = if let Some(c) = crop {
        let (lx, ly, cw, ch) =
            cropped_image_display_box(c.rect, c.effective_scale, c.scale_factor, c.img_px);
        div()
            .absolute()
            .left(px(lx))
            .top(px(ly))
            .w(px(cw))
            .h(px(ch))
            .child(img(src).size_full().object_fit(ObjectFit::Contain))
            .into_any_element()
    } else {
        img(src)
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    };
    let overlay_dbg = format!("{debug_id}-native-text");
    let mut wrap = div()
        .debug_selector(move || debug_id.clone())
        .relative()
        .w(px(display_size.0))
        .h(px(display_size.1))
        .flex_shrink_0()
        .child(image_el);
    if let Some((ov, bold_small_text)) = overlay {
        wrap = wrap.child(
            div()
                .debug_selector(move || overlay_dbg.clone())
                .absolute()
                .inset_0()
                .child(render_native_text_overlay(ov, bold_small_text)),
        );
    }
    wrap.into_any_element()
}
