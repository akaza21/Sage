//! Black-box contract tests for `DIAGRAM-FIT-1` (Phase 1a + R1 review fixes):
//! 1. Exact 1:1 DPI lock on painted boxes & shared Lightbox hi-res key (no 64 px Fit buckets).
//! 2. 2× premultiplied-BGRA box downsample pixel accuracy, alpha preservation, and budget fallback.
//! 3. Bounded 4-entry / 2 MB `ParsedSvg` LRU reuse, real production bold-weight swap, and crop reuse.
//! 4. Inline 4096 proportional crispness cap vs viewport `16384` intrinsic scale with crop cap.
//! 5. Cursor-anchored `Ctrl+Wheel` zoom invariance including Artifact Pane stage-height stability.
//! 6. Single shared 32 MB budget, immediate artifact-switch eviction, stale-gen guard, and idle teardown.

use std::sync::{Mutex, OnceLock};

use gpui::AppContext as _;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::mermaid::normalize::HOVER_GUTTER_H;
use sage_gpui::mermaid::zoom_stage::cropped_image_display_box;
use sage_gpui::mermaid::{
    MAX_CACHE_BYTES, MAX_INLINE_DISPLAY_EDGE, MAX_INLINE_RASTER_PIXELS, MAX_LIGHTBOX_RASTER_PIXELS,
    MAX_PARSED_SVG_CACHE_BYTES, MAX_SVG_DIMENSION, PARSED_SVG_LRU_CAP, ViewportRasterRequest,
    ViewportRasterSpec, ZoomPanState, bgra_to_render_image, cached_parsed_svg_bytes,
    clear_parsed_svg_cache, compute_artifact_stage_plan, compute_inline_display_size,
    compute_inline_raster_size, compute_viewport_raster_plan, diagram_cache_bytes,
    downsample_bgra_2x_premultiplied, inline_placeholder_height, make_lightbox_hi_res_key,
    parsed_svg_cache_stats, rasterize_diagram_for_viewport, release_all_viewport_rasters,
    render_svg_diagram, viewport_raster_debounce_ms, viewport_raster_for_stage,
    viewport_raster_pool_bytes,
};
use sage_gpui::state::RightPaneLens;

fn global_cache_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn fit_spec(stage_w: f32, stage_h: f32, dpr: f32) -> ViewportRasterSpec {
    ViewportRasterSpec {
        stage_w,
        stage_h,
        ..ViewportRasterSpec::default_fit(dpr)
    }
}

#[gpui::test]
fn exact_dpi_lock_and_lightbox_key_contracts(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
    let renderer = cx.update(|cx| cx.svg_renderer());
    let src = "flowchart LR\nA[Client] --> B[Router] --> C[Worker] --> D[Storage] --> E[Audit]";

    // Real rasterized image pixels match the painted box 1:1 across uncropped Fit & cropped Zoom.
    let fit = fit_spec(640.0, 400.0, 1.5);
    let fit_out = rasterize_diagram_for_viewport(src, false, true, fit, &renderer).unwrap();
    let fit_plan = compute_viewport_raster_plan(fit_out.width, fit_out.height, fit);
    let fit_sz = fit_out.render_image.size(0);
    assert_eq!(
        (fit_sz.width.0, fit_sz.height.0),
        (fit_plan.px_w, fit_plan.px_h)
    );
    assert!((fit_plan.display_w - fit_sz.width.0 as f32 / fit.scale_factor).abs() < 1e-4);
    assert!((fit_plan.display_h - fit_sz.height.0 as f32 / fit.scale_factor).abs() < 1e-4);

    let zoom = ViewportRasterSpec {
        fit_mode: false,
        zoom: 4.0,
        pan_x: 120.0,
        pan_y: 40.0,
        ..fit_spec(900.0, 560.0, 2.0)
    };
    let crop_out = rasterize_diagram_for_viewport(src, false, true, zoom, &renderer).unwrap();
    let crop = crop_out
        .crop
        .expect("4x wide diagram uses visible-region crop");
    let csz = crop_out.render_image.size(0);
    let (_, _, cw, ch) = cropped_image_display_box(
        crop,
        zoom.zoom,
        zoom.scale_factor,
        (csz.width.0, csz.height.0),
    );
    assert!((cw - csz.width.0 as f32 / zoom.scale_factor).abs() < 1e-3);
    assert!((ch - csz.height.0 as f32 / zoom.scale_factor).abs() < 1e-3);

    // 12 px Fit resize (inside old 64 px bucket) changes the real Lightbox hi-res key.
    let (s1, s2) = (fit_spec(920.0, 620.0, 1.5), fit_spec(932.0, 620.0, 1.5));
    let (p1, p2) = (
        compute_viewport_raster_plan(1800.0, 900.0, s1),
        compute_viewport_raster_plan(1800.0, 900.0, s2),
    );
    assert_ne!(
        make_lightbox_hi_res_key(0, src, true, 7, s1, p1),
        make_lightbox_hi_res_key(0, src, true, 7, s2, p2),
    );
    assert_eq!(
        (
            viewport_raster_debounce_ms(false, false),
            viewport_raster_debounce_ms(true, true),
            viewport_raster_debounce_ms(true, false)
        ),
        (0, 0, 90)
    );
}

#[gpui::test]
fn supersample_2x_premultiplied_downsample_and_budget_fallback(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
    let src = [255u8, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let down = downsample_bgra_2x_premultiplied(&src, 1, 1).expect("2x2 -> 1x1");
    assert_eq!(down, vec![255, 255, 255, 64]);

    let renderer = cx.update(|cx| cx.svg_renderer());
    let img = bgra_to_render_image(1, 1, &down, renderer.clone()).expect("bmp v3 alpha");
    assert_eq!(img.as_bytes(0).expect("bgra"), down.as_slice());

    let small = fit_spec(600.0, 400.0, 1.5);
    assert!(compute_viewport_raster_plan(1600.0, 800.0, small).supersample_2x);
    assert!(
        !compute_viewport_raster_plan(
            1600.0,
            800.0,
            ViewportRasterSpec {
                fit_mode: false,
                zoom: 1.0,
                ..small
            }
        )
        .supersample_2x
    );
    let huge = compute_viewport_raster_plan(3000.0, 2400.0, fit_spec(2200.0, 1600.0, 1.5));
    assert!(huge.shown_scale < 0.85 && !huge.supersample_2x);

    let wide = "flowchart LR\nA[Alpha] --> B[Beta] --> C[Gamma] --> D[Delta] --> E[Epsilon]";
    let out = rasterize_diagram_for_viewport(wide, false, true, small, &renderer).unwrap();
    let exp = compute_viewport_raster_plan(out.width, out.height, small);
    assert!(exp.supersample_2x);
    let sz = out.render_image.size(0);
    assert_eq!((sz.width.0, sz.height.0), (exp.px_w, exp.px_h));
}

#[gpui::test]
fn parsed_svg_lru_bold_weight_crop_reuse_and_eviction(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
    clear_parsed_svg_cache();
    let renderer = cx.update(|cx| cx.svg_renderer());
    let src = "flowchart LR\nA[Input] -->|ok| B[Parser] --> C[Output]";
    let s1 = ViewportRasterSpec {
        fit_mode: false,
        zoom: 1.0,
        ..fit_spec(700.0, 400.0, 1.0)
    };
    let _ = rasterize_diagram_for_viewport(src, false, true, s1, &renderer).unwrap();
    let _ = rasterize_diagram_for_viewport(
        src,
        false,
        true,
        ViewportRasterSpec { zoom: 1.25, ..s1 },
        &renderer,
    )
    .unwrap();
    assert_eq!(
        (
            parsed_svg_cache_stats().0,
            parsed_svg_cache_stats().2,
            parsed_svg_cache_stats().3
        ),
        (1, 1, 1)
    );

    // Real production weight swap (< 0.75 -> 600 Semibold, >= 0.75 -> 500) verified on parsed SVG bytes.
    let _ = rasterize_diagram_for_viewport(
        src,
        false,
        true,
        ViewportRasterSpec { zoom: 0.5, ..s1 },
        &renderer,
    )
    .unwrap();
    let normal_svg =
        String::from_utf8(cached_parsed_svg_bytes(src, false, true, false).unwrap()).unwrap();
    let bold_svg =
        String::from_utf8(cached_parsed_svg_bytes(src, false, true, true).unwrap()).unwrap();
    assert!(
        normal_svg.contains("font-weight=\"500\"") && !normal_svg.contains("font-weight=\"600\"")
    );
    assert!(
        bold_svg.contains("font-weight=\"600\"")
            && bold_svg.contains("font-weight:600;")
            && !bold_svg.contains("font-weight=\"500\"")
    );

    // Cold cropped miss parses once (no double-parse) and repeats reuse the cropped ParsedSvg.
    clear_parsed_svg_cache();
    let big_svg = "<svg width=\"8000\" height=\"2000\" viewBox=\"0 0 8000 2000\"><rect width=\"8000\" height=\"2000\" fill=\"#222\"/></svg>";
    let crop_spec = ViewportRasterSpec {
        fit_mode: false,
        zoom: 1.0,
        ..fit_spec(800.0, 500.0, 1.5)
    };
    let out = rasterize_diagram_for_viewport(big_svg, true, true, crop_spec, &renderer).unwrap();
    assert!(out.crop.is_some() && parsed_svg_cache_stats().3 == 1);
    let _ = rasterize_diagram_for_viewport(big_svg, true, true, crop_spec, &renderer).unwrap();
    assert_eq!(
        (parsed_svg_cache_stats().2, parsed_svg_cache_stats().3),
        (1, 1)
    );

    for i in 0..6 {
        let d = format!("flowchart TD\nN{i}[Node {i}] --> M{i}[Next {i}]");
        let _ = rasterize_diagram_for_viewport(&d, false, true, s1, &renderer).unwrap();
    }
    let (entries, bytes, _, _) = parsed_svg_cache_stats();
    assert!(entries <= PARSED_SVG_LRU_CAP && bytes <= MAX_PARSED_SVG_CACHE_BYTES);
}

#[test]
fn inline_4096_crisp_cap_vs_viewport_16384_crop() {
    assert_eq!(
        (MAX_INLINE_DISPLAY_EDGE, MAX_SVG_DIMENSION),
        (4096.0, 16384.0)
    );
    let (dw, dh) = compute_inline_display_size(6000.0, 1200.0);
    let (rw, rh) = compute_inline_raster_size(6000.0, 1200.0, 1.5);
    assert!((dw - 4096.0).abs() < 1e-2 && (dh - 819.2).abs() < 0.2);
    assert!(rw as f32 / dw >= 0.99 && (rw as f32 * rh as f32) <= MAX_INLINE_RASTER_PIXELS + 4096.0);
    assert_eq!(
        inline_placeholder_height(8000.0, 640.0, true),
        MAX_INLINE_DISPLAY_EDGE + HOVER_GUTTER_H
    );

    let kept = render_svg_diagram("<svg width=\"8000\" height=\"4000\"></svg>").unwrap();
    let clamped = render_svg_diagram("<svg width=\"32768\" height=\"16384\"></svg>").unwrap();
    assert_eq!(
        (kept.width, kept.height, clamped.width, clamped.height),
        (8000.0, 4000.0, 16384.0, 8192.0)
    );
    let vp_plan = compute_viewport_raster_plan(
        12000.0,
        6000.0,
        ViewportRasterSpec {
            fit_mode: false,
            zoom: 1.0,
            ..fit_spec(1000.0, 640.0, 1.5)
        },
    );
    assert!(
        vp_plan.crop.is_some()
            && (vp_plan.px_w as f32 * vp_plan.px_h as f32) <= MAX_LIGHTBOX_RASTER_PIXELS + 4096.0
    );
}

#[test]
fn cursor_anchored_wheel_zoom_and_artifact_pane_stage_stability() {
    // Artifact Pane: stage_h stays invariant from Fit across Ctrl+Wheel ticks so anchor never slides.
    let mut vp = ZoomPanState::fit();
    let (v0, p0) = compute_artifact_stage_plan(vp, Some(524.0), 640.0, 524.0, (1800.0, 400.0), 1.5);
    let (cdx, cdy) = (110.0, -35.0);
    let (ux, uy) = (cdx / p0.shown_scale, cdy / p0.shown_scale);
    for _ in 0..4 {
        let eff = vp.fit_mode.then_some(p0.shown_scale);
        vp.apply_wheel_zoom_from(1.5, eff, Some((cdx, cdy)));
        let (vn, _) =
            compute_artifact_stage_plan(vp, Some(524.0), 640.0, 524.0, (1800.0, 400.0), 1.5);
        assert_eq!(
            vn.stage_h, v0.stage_h,
            "Artifact Pane stage_h must not drift during wheel zoom"
        );
        assert!((vp.pan_x + ux * vp.zoom - cdx).abs() < 1e-2);
        assert!((vp.pan_y + uy * vp.zoom - cdy).abs() < 1e-2);
    }
    let mut max_vp = ZoomPanState::natural_100();
    max_vp.set_zoom(4.0);
    max_vp.pan_x = 42.0;
    max_vp.apply_wheel_zoom_from(2.0, None, Some((100.0, 50.0)));
    assert!((max_vp.pan_x - 42.0).abs() < 1e-3);
}

#[gpui::test]
fn artifact_pane_shared_budget_eviction_and_idle_teardown(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
    clear_parsed_svg_cache();
    cx.background_executor.allow_parking();
    let root = std::env::temp_dir().join(format!("sage-diag-fit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let runtime = sage_gpui::runtime::BackendRuntime::open_in(root.join("profile")).unwrap();
    let wb = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(runtime);
        s.window_mode = WorkbenchWindowMode::Agent;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.active_chat_id = Some("chat-1".to_owned());
        s
    });
    let src1 = "flowchart LR\nA[Start] --> B[Transform] --> C[Validate] --> D[Persist] --> E[Done]";
    let src2 = "flowchart TD\nX[Ingest] --> Y[Index] --> Z[Serve]";
    let spec = fit_spec(520.0, 360.0, 1.5);
    let plan = compute_viewport_raster_plan(1200.0, 320.0, spec);
    let make_req = |stage_id, src, discrete_click| ViewportRasterRequest {
        stage_id,
        src,
        raw: false,
        dark: true,
        spec,
        plan,
        discrete_click,
    };

    assert!(
        cx.update(|cx| viewport_raster_for_stage(
            make_req("rp-art-v-1", src1, false),
            &wb,
            |_| {},
            cx
        ))
        .is_none()
    );
    cx.run_until_parked();
    let ready = cx
        .update(|cx| {
            viewport_raster_for_stage(make_req("rp-art-v-1", src1, false), &wb, |_| {}, cx)
        })
        .expect("ready");
    assert!(ready.byte_size > 0 && viewport_raster_pool_bytes() > 0);
    assert!(diagram_cache_bytes() + viewport_raster_pool_bytes() <= MAX_CACHE_BYTES);

    // Switching artifacts inside the same Artifacts lens immediately evicts the previous artifact.
    assert!(
        cx.update(|cx| viewport_raster_for_stage(
            make_req("rp-art-v-2", src2, true),
            &wb,
            |_| {},
            cx
        ))
        .is_none()
    );
    assert_eq!(viewport_raster_pool_bytes(), 0);
    cx.run_until_parked();
    assert!(viewport_raster_pool_bytes() > 0);

    // Leaving Artifacts lens with Lightbox closed drains pool AND clears idle ParsedSvg LRU.
    wb.update(cx, |s, cx| {
        s.right_pane_lens = RightPaneLens::Changes;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        (viewport_raster_pool_bytes(), parsed_svg_cache_stats().0),
        (0, 0)
    );

    // Rapid leave + return while a raster is in flight never installs a stale drained generation.
    wb.update(cx, |s, cx| {
        s.right_pane_lens = RightPaneLens::Artifacts;
        cx.notify();
    });
    let _ = cx.update(|cx| {
        viewport_raster_for_stage(make_req("rp-art-v-3", src1, false), &wb, |_| {}, cx)
    });
    cx.update(release_all_viewport_rasters);
    let _ = cx.update(|cx| {
        viewport_raster_for_stage(make_req("rp-art-v-3", src2, true), &wb, |_| {}, cx)
    });
    cx.run_until_parked();
    let active = cx
        .update(|cx| {
            viewport_raster_for_stage(make_req("rp-art-v-3", src2, false), &wb, |_| {}, cx)
        })
        .expect("fresh gen");
    assert!(active.byte_size > 0);
    cx.update(release_all_viewport_rasters);
    assert_eq!(viewport_raster_pool_bytes(), 0);
    let _ = std::fs::remove_dir_all(&root);
}
