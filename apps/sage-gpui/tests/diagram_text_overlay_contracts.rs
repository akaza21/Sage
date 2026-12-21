//! Black-box contract tests for `DIAGRAM-FIT-2` (Phase 1b native GPUI `<text>` overlay):
//! 1. Shapes-only split, Dark/Light themes, whitespace collapse, anchor-aware clamp, group inheritance, and fallbacks.
//! 2. Exact viewBox coordinate mapping, GPUI baseline math, sub-6px proportional scaling (`DF2-1`), and weight hierarchy (`DF2-5`).
//! 3. Threshold boundary, real GPUI atomic overlay mount/unmount, overlay memory accounting (`DF2-7`), and full-text export (`DF2-8`).

use gpui::{FontWeight, ImageSource};
use sage_gpui::mermaid::{
    DIAGRAM_NATURAL_FONT_PX, DiagramRasterSpec, MAX_NATIVE_TEXT_RUNS, TextAnchor, TextBaseline,
    ViewportRasterSpec, clear_parsed_svg_cache, compute_overlay_font_px, compute_run_paint_origin,
    diagram_theme_hex, encode_bgra_png, map_svg_point_to_box, prepare_export_svg,
    rasterize_diagram_for_export, rasterize_diagram_for_inline, rasterize_diagram_for_viewport,
    render_image_with_optional_overlay, render_mermaid_svg, resolve_overlay_font_weight,
    should_use_native_text_overlay, split_shapes_and_text_runs,
};

#[test]
fn shapes_split_and_fallback_matrix_contract() {
    let (dark_hex, light_hex) = (diagram_theme_hex(true).text, diagram_theme_hex(false).text);
    // Table-driven real Mermaid outputs: (src, dark, expect_shapes_has_text, expected_run_substring).
    let matrix = [
        (
            "flowchart LR\nA[\"Line 1<br/>A & B < C\"] -->|go| B[End]",
            true,
            false,
            "A & B < C",
        ),
        ("flowchart LR\nA[Start] --> B[End]", false, false, "Start"),
        (
            "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nU->>S: Login",
            true,
            false,
            "Login",
        ),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\n  string id PK\n}",
            true,
            false,
            "PK",
        ),
        (
            "gitGraph\n  commit id:\"C0\"\n  branch feat\n  checkout feat\n  commit id:\"F1\"",
            true,
            true,
            "main",
        ),
        (
            "xychart-beta\n  title \"Sales\"\n  x-axis [Q1, Q2]\n  y-axis \"Revenue\" 0 --> 100\n  bar [40, 80]",
            true,
            true,
            "Sales",
        ),
    ];
    let mut dark_flow_col = None;
    for (idx, &(src, dark, keep_text, needle)) in matrix.iter().enumerate() {
        let hex = if dark { &dark_hex } else { &light_hex };
        let d = render_mermaid_svg(src, dark).unwrap();
        let (shapes, ov) = split_shapes_and_text_runs(&d.svg, &d.text_boxes, hex).unwrap();
        let s_svg = String::from_utf8(shapes).unwrap();
        assert_eq!(s_svg.contains("<text"), keep_text, "case {idx}");
        assert!(
            ov.runs.iter().any(|r| r.text.contains(needle)),
            "case {idx}"
        );
        if idx == 0 {
            assert!(
                ov.runs.iter().any(|r| r.text == "go")
                    && ov.runs.iter().any(|r| r.max_width_svg.is_some())
            );
            dark_flow_col = Some(ov.runs[0].color);
        } else if idx == 1 {
            assert_ne!(Some(ov.runs[0].color), dark_flow_col);
        } else if idx == 2 {
            assert!(ov.viewbox.0 < 0.0 && ov.viewbox.1 < 0.0);
        } else if idx == 3 {
            assert!(
                ov.runs
                    .iter()
                    .any(|r| r.text == "PK" && r.font_weight >= 600)
            );
            assert!(
                ov.runs
                    .iter()
                    .any(|r| r.text == "string" && r.anchor == TextAnchor::End)
            );
        } else if idx == 5 {
            assert!(s_svg.contains("rotate(-90") && s_svg.contains("Revenue"));
        }
    }

    // Group fill/font-size inheritance (`DF2-11`), hidden/symbol/lengthAdjust fallback,
    // whitespace collapse (`DF2-6`), anchor-relative box clamp (`DF2-4`), em dy, and fill-opacity.
    let synth = concat!(
        "<svg viewBox=\"-20 -10 400 200\">",
        "<g transform=\"translate(10, 5)\" fill=\"#22C55E\" font-size=\"12px\">",
        "<text x=\"100\" y=\"40\" dy=\"0em\" fill-opacity=\"0.75\" style=\"text-anchor: start;\">",
        "<tspan x=\"100\" dy=\"0em\" font-weight=\"600\">  Title\n\t  One  </tspan><tspan x=\"100\" dy=\"1.5em\">Sub</tspan>",
        "</text></g>",
        "<g display=\"none\"><text x=\"10\" y=\"10\">Hidden</text></g>",
        "<symbol><text x=\"10\" y=\"20\">Sym</text></symbol>",
        "<text x=\"50\" y=\"90\" lengthAdjust=\"spacing\" textLength=\"80\">C4Fit</text>",
        "</svg>"
    );
    let (s_shapes, s_ov) =
        split_shapes_and_text_runs(synth.as_bytes(), &[(0.0, 0.0, 200.0, 100.0)], &dark_hex)
            .unwrap();
    let s_svg = String::from_utf8(s_shapes).unwrap();
    assert!(s_svg.contains("C4Fit") && s_svg.contains("Hidden") && s_svg.contains("Sym"));
    assert_eq!(s_ov.runs.len(), 2);
    assert_eq!(s_ov.runs[0].text.as_ref(), "Title One");
    assert_eq!(
        (
            s_ov.runs[0].x,
            s_ov.runs[0].y,
            s_ov.runs[0].font_size,
            s_ov.runs[0].font_weight
        ),
        (110.0, 45.0, 12.0, 600)
    );
    assert!(
        (s_ov.runs[0].color.a - 0.75).abs() < 0.02
            && (s_ov.runs[0].max_width_svg.unwrap() - 86.0).abs() < 0.5
    );
    assert!((s_ov.runs[1].y - 63.0).abs() < 1e-3);

    let mut over = String::from("<svg viewBox=\"0 0 100 100\">");
    for i in 0..=MAX_NATIVE_TEXT_RUNS {
        over.push_str(&format!("<text x=\"10\" y=\"{i}\">R{i}</text>"));
    }
    over.push_str("</svg>");
    assert!(split_shapes_and_text_runs(over.as_bytes(), &[], &dark_hex).is_none());
    assert!(
        split_shapes_and_text_runs(
            b"<svg><g><text x=\"1\" y=\"1\">X</text></svg>",
            &[],
            &dark_hex
        )
        .is_none()
    );
}

#[test]
fn coordinate_mapping_and_baseline_alignment_contract() {
    for (vb, origin, size, pt, exp) in [
        (
            (0.0, 0.0, 800.0, 400.0),
            (10.0, 20.0),
            (400.0, 200.0),
            (400.0, 200.0),
            (210.0, 120.0),
        ),
        (
            (-50.0, -10.0, 600.0, 300.0),
            (0.0, 0.0),
            (600.0, 300.0),
            (-50.0, -10.0),
            (0.0, 0.0),
        ),
        (
            (-50.0, -10.0, 600.0, 300.0),
            (12.0, 8.0),
            (1500.0, 750.0),
            (250.0, 140.0),
            (762.0, 383.0),
        ),
    ] {
        let got = map_svg_point_to_box(pt.0, pt.1, vb, origin, size);
        assert!((got.0 - exp.0).abs() < 1e-3 && (got.1 - exp.1).abs() < 1e-3);
    }

    let (sx, sy, w, asc, desc) = (100.0, 50.0, 40.0, 11.0, 3.0);
    assert_eq!(
        compute_run_paint_origin(
            TextAnchor::Start,
            TextBaseline::Alphabetic,
            sx,
            sy,
            w,
            asc,
            desc
        ),
        (sx, sy - asc)
    );
    assert_eq!(
        compute_run_paint_origin(
            TextAnchor::Middle,
            TextBaseline::Middle,
            sx,
            sy,
            w,
            asc,
            desc
        ),
        (80.0, 43.0)
    );
    assert_eq!(
        compute_run_paint_origin(TextAnchor::End, TextBaseline::Central, sx, sy, w, asc, desc),
        (60.0, 43.0)
    );
    assert_eq!(
        compute_run_paint_origin(
            TextAnchor::Start,
            TextBaseline::Hanging,
            sx,
            sy,
            w,
            asc,
            desc
        )
        .1,
        sy
    );

    let tiny = compute_overlay_font_px(14.0, 0.30).expect("4.2 px paints proportionally");
    assert!((4.0..=14.0 * 0.30).contains(&tiny) && compute_overlay_font_px(14.0, 0.05).is_none());
    for (w_in, bold, exp) in [
        (500, false, FontWeight::MEDIUM),
        (600, false, FontWeight::SEMIBOLD),
        (700, false, FontWeight::BOLD),
        (500, true, FontWeight::SEMIBOLD),
        (600, true, FontWeight::BOLD),
        (700, true, FontWeight::EXTRA_BOLD),
    ] {
        assert_eq!(resolve_overlay_font_weight(w_in, bold), exp);
    }
}

#[gpui::test]
fn threshold_atomic_swap_and_full_text_export_contract(cx: &mut gpui::TestAppContext) {
    clear_parsed_svg_cache();
    assert!(!should_use_native_text_overlay(
        false,
        5.99 / DIAGRAM_NATURAL_FONT_PX,
        10
    ));
    assert!(should_use_native_text_overlay(
        false,
        6.00 / DIAGRAM_NATURAL_FONT_PX,
        10
    ));
    assert!(
        !should_use_native_text_overlay(true, 1.0, 10)
            && !should_use_native_text_overlay(false, 1.0, 0)
    );
    assert!(!should_use_native_text_overlay(
        false,
        1.0,
        MAX_NATIVE_TEXT_RUNS + 1
    ));

    let renderer = cx.update(|cx| cx.svg_renderer());
    let src = "flowchart LR\nA[Gateway] -->|route| B[Worker]";
    let raw_svg = "<svg viewBox=\"0 0 200 80\"><text x=\"20\" y=\"40\">Raw</text></svg>";
    let inline_m = rasterize_diagram_for_inline(
        src,
        false,
        true,
        DiagramRasterSpec { scale_factor: 1.0 },
        &renderer,
    )
    .unwrap();
    let inline_r = rasterize_diagram_for_inline(
        raw_svg,
        true,
        true,
        DiagramRasterSpec { scale_factor: 1.0 },
        &renderer,
    )
    .unwrap();
    assert!(inline_m.text_overlay.is_some() && inline_r.text_overlay.is_none());
    assert!(inline_m.byte_size > inline_m.render_image.as_bytes(0).unwrap().len());

    let base = ViewportRasterSpec {
        stage_w: 800.0,
        stage_h: 480.0,
        fit_mode: false,
        zoom: 0.60,
        pan_x: 0.0,
        pan_y: 0.0,
        scale_factor: 1.0,
    };
    let vp_hi = rasterize_diagram_for_viewport(src, false, true, base, &renderer).unwrap();
    let vp_lo = rasterize_diagram_for_viewport(
        src,
        false,
        true,
        ViewportRasterSpec { zoom: 0.30, ..base },
        &renderer,
    )
    .unwrap();
    let vp_raw = rasterize_diagram_for_viewport(raw_svg, true, true, base, &renderer).unwrap();
    assert!(
        vp_hi.text_overlay.is_some()
            && vp_lo.text_overlay.is_none()
            && vp_raw.text_overlay.is_none()
    );

    struct OverlayHost(sage_gpui::mermaid::CachedDiagram);
    impl gpui::Render for OverlayHost {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            render_image_with_optional_overlay(
                "ov-atomic".into(),
                ImageSource::Render(self.0.render_image.clone()),
                (self.0.width, self.0.height),
                None,
                self.0.text_overlay.clone().map(|ov| (ov, false)),
            )
        }
    }
    let (host, vcx) = cx.add_window_view(|_, _| OverlayHost(vp_hi.clone()));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("ov-atomic-native-text").is_some());
    host.update(vcx, |h, cx| {
        h.0 = vp_lo.clone();
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("ov-atomic-native-text").is_none());

    let exp_svg = String::from_utf8(prepare_export_svg(src, false, true).unwrap()).unwrap();
    assert!(exp_svg.contains("<text") && exp_svg.contains("Gateway"));
    let exp_img = rasterize_diagram_for_export(src, false, true, 1.0, &renderer).unwrap();
    let (sz, exp_bytes, shapes_bytes) = (
        exp_img.size(0),
        exp_img.as_bytes(0).unwrap(),
        inline_m.render_image.as_bytes(0).unwrap(),
    );
    let diff_px = exp_bytes
        .chunks_exact(4)
        .zip(shapes_bytes.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(exp_bytes.len() == shapes_bytes.len() && diff_px >= 100);
    assert!(
        encode_bgra_png(sz.width.0 as u32, sz.height.0 as u32, exp_bytes)
            .unwrap()
            .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
    );
}
