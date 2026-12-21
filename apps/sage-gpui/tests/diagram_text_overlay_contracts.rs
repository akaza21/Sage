//! Black-box contract tests for `DIAGRAM-FIT-2` (Phase 1b native GPUI `<text>` overlay):
//! 1. Shapes-only split & fallback-in-place matrix (Flowchart, Sequence, ER, GitGraph, XYChart, C4, raw SVG, >1500 cap).
//! 2. Exact viewBox (zero & negative origin) coordinate mapping and GPUI baseline origin math.
//! 3. 5.99 vs 6.00 CSS px threshold gating, atomic viewport swap, and full-text PNG/SVG export safety.

use sage_gpui::mermaid::{
    DIAGRAM_NATURAL_FONT_PX, DiagramRasterSpec, MAX_NATIVE_TEXT_RUNS, TextAnchor, TextBaseline,
    ViewportRasterSpec, clear_parsed_svg_cache, compute_run_paint_origin, diagram_theme_hex,
    encode_bgra_png, map_svg_point_to_box, prepare_export_svg, rasterize_diagram_for_export,
    rasterize_diagram_for_inline, rasterize_diagram_for_viewport, render_mermaid_svg,
    should_use_native_text_overlay, split_shapes_and_text_runs,
};

#[test]
fn shapes_split_and_fallback_matrix_contract() {
    let hex = diagram_theme_hex(true).text;

    // Table-driven real Mermaid outputs across Flowchart, Sequence, ER, GitGraph, XYChart, and C4.
    let flow = render_mermaid_svg(
        "flowchart LR\nA[\"Line 1<br/>A & B < C\"] -->|go| B[End]",
        true,
    )
    .unwrap();
    let (flow_shapes, flow_ov) =
        split_shapes_and_text_runs(&flow.svg, &flow.text_boxes, &hex).expect("flowchart split");
    let flow_svg = String::from_utf8(flow_shapes).unwrap();
    assert!(
        !flow_svg.contains("<text"),
        "flowchart shapes must strip text"
    );
    assert!(flow_ov.runs.iter().any(|r| r.text.contains("A & B < C")));
    assert!(flow_ov.runs.iter().any(|r| r.text == "go"));
    assert!(flow_ov.runs.iter().any(|r| r.max_width_svg.is_some()));

    let seq = render_mermaid_svg(
        "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nU->>S: Login",
        true,
    )
    .unwrap();
    let (seq_shapes, seq_ov) =
        split_shapes_and_text_runs(&seq.svg, &seq.text_boxes, &hex).expect("sequence split");
    assert!(!String::from_utf8(seq_shapes).unwrap().contains("<text"));
    assert!(seq_ov.viewbox.0 < 0.0 && seq_ov.viewbox.1 < 0.0);
    assert!(seq_ov.runs.iter().any(|r| r.text == "Login"));

    let er = render_mermaid_svg(
        "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\n  string id PK\n}",
        true,
    )
    .unwrap();
    let (_, er_ov) = split_shapes_and_text_runs(&er.svg, &er.text_boxes, &hex).expect("er split");
    assert!(
        er_ov
            .runs
            .iter()
            .any(|r| r.text == "PK" && r.font_weight >= 600)
    );
    assert!(
        er_ov
            .runs
            .iter()
            .any(|r| r.text == "string" && r.anchor == TextAnchor::End)
    );

    let git = render_mermaid_svg(
        "gitGraph\n  commit id:\"C0\"\n  branch feat\n  checkout feat\n  commit id:\"F1\"",
        true,
    )
    .unwrap();
    let (git_shapes, git_ov) =
        split_shapes_and_text_runs(&git.svg, &git.text_boxes, &hex).expect("gitgraph split");
    let git_svg = String::from_utf8(git_shapes).unwrap();
    assert!(
        git_svg.contains("<text"),
        "rotated git commits stay in shapes_svg"
    );
    assert!(
        git_ov
            .runs
            .iter()
            .any(|r| r.text == "main" || r.text == "feat")
    );

    let xy = render_mermaid_svg(
        "xychart-beta\n  title \"Sales\"\n  x-axis [Q1, Q2]\n  y-axis \"Revenue\" 0 --> 100\n  bar [40, 80]",
        true,
    )
    .unwrap();
    let (xy_shapes, xy_ov) =
        split_shapes_and_text_runs(&xy.svg, &xy.text_boxes, &hex).expect("xychart split");
    let xy_svg = String::from_utf8(xy_shapes).unwrap();
    assert!(xy_svg.contains("rotate(-90") && xy_svg.contains("Revenue"));
    assert!(xy_ov.runs.iter().any(|r| r.text == "Sales"));

    // C4 lengthAdjust fallback-in-place + translated group + em dy + style text-anchor + fill-opacity.
    let c4_svg = concat!(
        "<svg viewBox=\"-20 -10 400 200\">",
        "<g transform=\"translate(10, 5)\">",
        "<text x=\"30\" y=\"40\" dy=\"0em\" fill=\"#e2e8f0\" fill-opacity=\"0.75\" style=\"text-anchor: middle; font-size: 14px\">",
        "<tspan x=\"30\" dy=\"0em\" font-weight=\"600\">Title</tspan><tspan x=\"30\" dy=\"1.5em\">Sub</tspan>",
        "</text></g>",
        "<text x=\"50\" y=\"90\" lengthAdjust=\"spacing\" textLength=\"80\">C4Fit</text>",
        "</svg>"
    );
    let (c4_shapes, c4_ov) = split_shapes_and_text_runs(c4_svg.as_bytes(), &[], &hex).unwrap();
    assert!(String::from_utf8(c4_shapes).unwrap().contains("C4Fit"));
    assert_eq!(c4_ov.runs.len(), 2);
    assert_eq!(
        (
            c4_ov.runs[0].x,
            c4_ov.runs[0].y,
            c4_ov.runs[0].anchor,
            c4_ov.runs[0].font_weight
        ),
        (40.0, 45.0, TextAnchor::Middle, 600)
    );
    assert!((c4_ov.runs[0].color.a - 0.75).abs() < 0.02);
    assert!((c4_ov.runs[1].y - 66.0).abs() < 1e-3);

    // Fail-closed caps: > MAX_NATIVE_TEXT_RUNS and unbalanced XML return None.
    let mut over = String::from("<svg viewBox=\"0 0 100 100\">");
    for i in 0..=MAX_NATIVE_TEXT_RUNS {
        over.push_str(&format!("<text x=\"10\" y=\"{i}\">R{i}</text>"));
    }
    over.push_str("</svg>");
    assert!(split_shapes_and_text_runs(over.as_bytes(), &[], &hex).is_none());
    assert!(
        split_shapes_and_text_runs(b"<svg><g><text x=\"1\" y=\"1\">X</text></svg>", &[], &hex)
            .is_none()
    );
}

#[test]
fn coordinate_mapping_and_baseline_alignment_contract() {
    let cases = [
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
    ];
    for (vb, origin, size, pt, exp) in cases {
        let got = map_svg_point_to_box(pt.0, pt.1, vb, origin, size);
        assert!((got.0 - exp.0).abs() < 1e-3 && (got.1 - exp.1).abs() < 1e-3);
    }

    let (sx, sy, w, asc, desc) = (100.0, 50.0, 40.0, 11.0, 3.0);
    let (ax, ay) = compute_run_paint_origin(
        TextAnchor::Start,
        TextBaseline::Alphabetic,
        sx,
        sy,
        w,
        asc,
        desc,
    );
    assert_eq!((ax, ay + asc), (sx, sy));
    let (mx, my) = compute_run_paint_origin(
        TextAnchor::Middle,
        TextBaseline::Middle,
        sx,
        sy,
        w,
        asc,
        desc,
    );
    assert_eq!((mx, my), (80.0, 43.0));
    let (cx, cy) =
        compute_run_paint_origin(TextAnchor::End, TextBaseline::Central, sx, sy, w, asc, desc);
    assert_eq!((cx, cy), (60.0, 43.0));
    let (_, hy) = compute_run_paint_origin(
        TextAnchor::Start,
        TextBaseline::Hanging,
        sx,
        sy,
        w,
        asc,
        desc,
    );
    assert_eq!(hy, sy);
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
    assert!(!should_use_native_text_overlay(true, 1.0, 10));
    assert!(!should_use_native_text_overlay(false, 1.0, 0));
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

    let exp_svg = String::from_utf8(prepare_export_svg(src, false, true).unwrap()).unwrap();
    assert!(exp_svg.contains("<text") && exp_svg.contains("Gateway"));

    let exp_img = rasterize_diagram_for_export(src, false, true, 1.0, &renderer).unwrap();
    let sz = exp_img.size(0);
    let exp_bytes = exp_img.as_bytes(0).unwrap();
    let png = encode_bgra_png(sz.width.0 as u32, sz.height.0 as u32, exp_bytes).unwrap();
    assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
    assert_ne!(
        exp_bytes,
        inline_m.render_image.as_bytes(0).unwrap(),
        "export PNG must render full text pixels unlike shapes-only inline image"
    );
}
