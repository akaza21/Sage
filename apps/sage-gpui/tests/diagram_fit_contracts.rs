//! Black-box contract tests for `DIAGRAM-FIT-1` (Phase 1a):
//! 1. Exact 1:1 DPI lock, display parity, and removal of 64 px Fit bucketing.
//! 2. 2× premultiplied-BGRA box downsample pixel accuracy, alpha preservation, and budget fallback.
//! 3. Bounded 4-entry / 2 MB `ParsedSvg` LRU reuse, weight split, and eviction cap.
//! 4. `16384` intrinsic dimension clamp with strict raster caps + `< 0.75` Semibold weight.
//! 5. Cursor-anchored `Ctrl+Wheel` zoom invariance across Fit and zoomed/panned states.
//! 6. Artifact Pane (`!frameless`) viewport re-rasterization and clean teardown on tab leave/close.

use std::sync::{Mutex, OnceLock};

use gpui::AppContext as _;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::mermaid::{
    MAX_CACHE_BYTES, MAX_INLINE_RASTER_PIXELS, MAX_LIGHTBOX_RASTER_PIXELS,
    MAX_PARSED_SVG_CACHE_BYTES, MAX_SVG_DIMENSION, PARSED_SVG_LRU_CAP, ViewportRasterRequest,
    ViewportRasterSpec, ZoomPanState, bgra_to_render_image, clear_parsed_svg_cache,
    compute_inline_raster_size, compute_viewport_raster_plan, downsample_bgra_2x_premultiplied,
    inject_mermaid_theme_css_with_weight, make_viewport_stage_key, parsed_svg_cache_stats,
    rasterize_diagram_for_viewport, release_viewport_raster, render_svg_diagram,
    viewport_raster_debounce_ms, viewport_raster_for_stage, viewport_raster_pool_bytes,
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

#[test]
fn exact_dpi_lock_and_no_bucket_staleness() {
    for (w, h, sw, sh, dpr) in [
        (1600.0, 900.0, 920.0, 620.0, 1.5),
        (1600.0, 900.0, 932.0, 620.0, 1.5),
        (320.0, 180.0, 960.0, 640.0, 2.0),
        (18.0, 12.0, 480.0, 320.0, 1.0),
    ] {
        let plan = compute_viewport_raster_plan(w, h, fit_spec(sw, sh, dpr));
        assert!(plan.crop.is_none());
        assert_eq!(plan.px_w, (plan.display_w * dpr).round() as i32);
        assert_eq!(plan.px_h, (plan.display_h * dpr).round() as i32);
        assert!((plan.display_w - plan.px_w as f32 / dpr).abs() < 1e-4);
        assert!((plan.display_h - plan.px_h as f32 / dpr).abs() < 1e-4);
    }
    let (s1, s2) = (fit_spec(920.0, 620.0, 1.5), fit_spec(932.0, 620.0, 1.5));
    let (p1, p2) = (
        compute_viewport_raster_plan(1800.0, 900.0, s1),
        compute_viewport_raster_plan(1800.0, 900.0, s2),
    );
    assert_ne!((p1.px_w, p1.px_h), (p2.px_w, p2.px_h));
    assert_ne!(
        make_viewport_stage_key("flowchart LR\nA-->B", false, true, 1, s1, p1),
        make_viewport_stage_key("flowchart LR\nA-->B", false, true, 1, s2, p2),
    );
    assert_eq!(
        (
            viewport_raster_debounce_ms(false, false),
            viewport_raster_debounce_ms(true, true),
            viewport_raster_debounce_ms(true, false),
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
fn parsed_svg_lru_reuses_and_evicts_within_cap(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
    clear_parsed_svg_cache();
    let renderer = cx.update(|cx| cx.svg_renderer());
    let src = "flowchart LR\nA[Input] --> B[Parser] --> C[Output]";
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
    let (entries, bytes, hits, misses) = parsed_svg_cache_stats();
    assert_eq!((entries, hits, misses), (1, 1, 1));
    assert!(bytes <= MAX_PARSED_SVG_CACHE_BYTES);

    let _ = rasterize_diagram_for_viewport(
        src,
        false,
        true,
        ViewportRasterSpec { zoom: 0.5, ..s1 },
        &renderer,
    )
    .unwrap();
    assert_eq!(parsed_svg_cache_stats().0, 2);
    for i in 0..6 {
        let d = format!("flowchart TD\nN{i}[Node {i}] --> M{i}[Next {i}]");
        let _ = rasterize_diagram_for_viewport(&d, false, true, s1, &renderer).unwrap();
    }
    let (entries, bytes, _, _) = parsed_svg_cache_stats();
    assert!(entries <= PARSED_SVG_LRU_CAP && bytes <= MAX_PARSED_SVG_CACHE_BYTES);
}

#[test]
fn intrinsic_16384_clamp_and_semibold_small_text() {
    assert_eq!(MAX_SVG_DIMENSION, 16384.0);
    let kept = render_svg_diagram("<svg width=\"8000\" height=\"4000\"></svg>").unwrap();
    let clamped = render_svg_diagram("<svg width=\"32768\" height=\"16384\"></svg>").unwrap();
    assert_eq!(
        (kept.width, kept.height, clamped.width, clamped.height),
        (8000.0, 4000.0, 16384.0, 8192.0)
    );
    let (iw, ih) = compute_inline_raster_size(12000.0, 6000.0, 2.0);
    assert!(
        iw <= 4096 && ih <= 4096 && (iw as f32 * ih as f32) <= MAX_INLINE_RASTER_PIXELS + 4096.0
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
    let low = compute_viewport_raster_plan(2000.0, 800.0, ViewportRasterSpec::default_fit(1.0));
    assert!(low.shown_scale < 0.75 && low.bold_small_text);
    let raw = "<svg viewBox=\"0 0 100 40\"><text x=\"10\" y=\"20\">Hi</text></svg>";
    assert!(inject_mermaid_theme_css_with_weight(raw, true, true).contains("font-weight=\"600\""));
    assert!(inject_mermaid_theme_css_with_weight(raw, true, false).contains("font-weight=\"500\""));
}

#[test]
fn cursor_anchored_wheel_zoom_pins_point_under_pointer() {
    let cases = [
        (ZoomPanState::fit(), Some(0.5), (120.0, -45.0), 1.5),
        (
            ZoomPanState {
                zoom: 1.25,
                fit_mode: false,
                pan_x: 35.0,
                pan_y: -20.0,
                dragging: false,
                drag_anchor: None,
            },
            None,
            (-90.0, 60.0),
            2.0,
        ),
        (
            ZoomPanState {
                zoom: 2.0,
                fit_mode: false,
                pan_x: -50.0,
                pan_y: 30.0,
                dragging: false,
                drag_anchor: None,
            },
            None,
            (80.0, -70.0),
            -1.5,
        ),
    ];
    for (mut vp, eff, (cdx, cdy), delta) in cases {
        let old_s = if vp.fit_mode { eff.unwrap() } else { vp.zoom };
        let (ox, oy) = if vp.fit_mode {
            (0.0, 0.0)
        } else {
            (vp.pan_x, vp.pan_y)
        };
        let (ux, uy) = ((cdx - ox) / old_s, (cdy - oy) / old_s);
        vp.apply_wheel_zoom_from(delta, eff, Some((cdx, cdy)));
        assert!(!vp.fit_mode);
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
fn artifact_pane_viewport_raster_and_clean_teardown(cx: &mut gpui::TestAppContext) {
    let _guard = global_cache_lock();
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
    let src = "flowchart LR\nA[Start] --> B[Transform] --> C[Validate] --> D[Persist] --> E[Done]";
    let spec = fit_spec(520.0, 360.0, 1.5);
    let plan = compute_viewport_raster_plan(1200.0, 320.0, spec);

    let req = |stage_id, discrete_click| ViewportRasterRequest {
        stage_id,
        src,
        raw: false,
        dark: true,
        spec,
        plan,
        discrete_click,
    };
    assert!(
        cx.update(|cx| viewport_raster_for_stage(req("art-1", false), &wb, |_| {}, cx))
            .is_none()
    );
    cx.run_until_parked();
    let entry = cx
        .update(|cx| viewport_raster_for_stage(req("art-1", false), &wb, |_| {}, cx))
        .expect("artifact viewport raster ready");
    assert!(viewport_raster_pool_bytes() > 0 && viewport_raster_pool_bytes() <= MAX_CACHE_BYTES);
    let exact = compute_viewport_raster_plan(entry.width, entry.height, spec);
    let sz = entry.render_image.size(0);
    assert_eq!((sz.width.0, sz.height.0), (exact.px_w, exact.px_h));

    wb.update(cx, |s, cx| {
        s.right_pane_lens = RightPaneLens::Changes;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(viewport_raster_pool_bytes(), 0);

    wb.update(cx, |s, cx| {
        s.right_pane_lens = RightPaneLens::Artifacts;
        cx.notify();
    });
    let _ = cx.update(|cx| viewport_raster_for_stage(req("art-2", true), &wb, |_| {}, cx));
    cx.run_until_parked();
    assert!(viewport_raster_pool_bytes() > 0);
    cx.update(|cx| release_viewport_raster("art-2", cx));
    assert_eq!(viewport_raster_pool_bytes(), 0);
    let _ = std::fs::remove_dir_all(&root);
}
