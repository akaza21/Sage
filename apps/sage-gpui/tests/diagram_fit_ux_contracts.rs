//! Black-box contract tests for `DIAGRAM-FIT-3` (Phase 2 huge-diagram Fit UX & ChatGPT-minimal toolbar):
//! 1. `DiagramHitIndex` extraction, `Node > EdgeLabel > Subgraph` priority, negative viewBox, and 512 cap.
//! 2. 4 px drag hysteresis, single-click-to-focus at 100% (with Artifact Pane stage-height growth), and readable silence.
//! 3. Callout quadrant clamping (`< 9.5 CSS px`) on wide/narrow stages and non-overlapping subgraph LOD (`< 0.45`, `<= 24`).
//! 4. ChatGPT-parity minimal 4-control zoom pill (`-`/`pct`/`+`/`Fit`) with ZERO `Fit W` button across surfaces.

use std::sync::Arc;

use gpui::{AppContext as _, Modifiers, MouseButton, point, px};
use sage_gpui::mermaid::*;

fn mk_box(r: (f32, f32, f32, f32), t: &str, p: Option<&str>, k: HitBoxKind) -> DiagramHitBox {
    DiagramHitBox {
        x: r.0,
        y: r.1,
        w: r.2,
        h: r.3,
        title: t.into(),
        parent_subgraph: p.map(str::to_owned),
        kind: k,
    }
}

fn mk_sub(r: (f32, f32, f32, f32), label: String) -> DiagramSubgraphBadge {
    DiagramSubgraphBadge {
        x: r.0,
        y: r.1,
        w: r.2,
        h: r.3,
        label,
    }
}

#[test]
fn hit_index_extraction_priority_and_bounds_cap_contract() {
    let flow = "flowchart LR\nsubgraph Outer[\"Platform\"]\nsubgraph Inner[\"Core Auth\"]\nA[Validate Token] -->|\"verify\"| B[Session Store]\nend\nend\n";
    let seq = "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nNote over U,S: TLS Handshake\nU->>S: Login Request\n";
    let c4 = "C4Context\nEnterprise_Boundary(b0, \"Cloud\") {\nPerson(u, \"Customer\", \"Web user\")\nSystem(s, \"Sage API\", \"Rust service\")\n}\nRel(u, s, \"Uses\")\n";
    for (idx, &(src, neg_vb, needle, parent)) in [
        (flow, false, "Validate Token", Some("Core Auth")),
        (seq, true, "TLS Handshake", None),
        (c4, true, "Sage API", Some("Cloud")),
    ]
    .iter()
    .enumerate()
    {
        let hi = render_mermaid(src, true).unwrap().hit_index.unwrap();
        assert!(hi.estimated_bytes() > 0 && hi.boxes.len() <= MAX_HIT_BOXES);
        assert!(
            !neg_vb || hi.viewbox.0 < 0.0 || hi.viewbox.1 < 0.0,
            "case {idx}"
        );
        let t = hi.boxes.iter().find(|b| b.title.contains(needle)).unwrap();
        if let Some(exp_p) = parent {
            assert_eq!(t.parent_subgraph.as_deref(), Some(exp_p), "case {idx}");
        }
        let ((ox, oy, iw, ih), (vx, vy, vw, vh)) = ((40.0, 24.0, 600.0, 300.0), hi.viewbox);
        let (cx, cy) = (t.x + t.w * 0.5, t.y + t.h * 0.5);
        let (mx, my) = (ox + ((cx - vx) / vw) * iw, oy + ((cy - vy) / vh) * ih);
        let (ux, uy) = pointer_to_svg_point((mx, my), (ox, oy), (iw, ih), hi.viewbox).unwrap();
        assert!((ux - cx).abs() < 1e-2 && (uy - cy).abs() < 1e-2);
        assert_eq!(hi.hit_test(ux, uy).unwrap().1.title, t.title);
        assert!(pointer_to_svg_point((ox - 1.0, oy), (ox, oy), (iw, ih), hi.viewbox).is_none());
    }

    let synth = DiagramHitIndex {
        viewbox: (0.0, 0.0, 200.0, 200.0),
        boxes: vec![
            mk_box(
                (0.0, 0.0, 200.0, 200.0),
                "Outer",
                None,
                HitBoxKind::Subgraph,
            ),
            mk_box(
                (10.0, 10.0, 100.0, 100.0),
                "Inner",
                Some("Outer"),
                HitBoxKind::Subgraph,
            ),
            mk_box(
                (20.0, 20.0, 60.0, 30.0),
                "Edge",
                Some("Inner"),
                HitBoxKind::EdgeLabel,
            ),
            mk_box(
                (30.0, 25.0, 20.0, 20.0),
                "Node",
                Some("Inner"),
                HitBoxKind::Node,
            ),
        ],
        subgraphs: Vec::new(),
    };
    for ((x, y), exp) in [
        ((35.0, 35.0), "Node"),
        ((25.0, 35.0), "Edge"),
        ((15.0, 15.0), "Inner"),
        ((190.0, 190.0), "Outer"),
    ] {
        assert_eq!(synth.hit_test(x, y).unwrap().1.title, exp);
    }

    let raw = "<svg viewBox=\"0 0 100 50\"><rect width=\"100\" height=\"50\"/></svg>";
    assert!(render_svg_diagram(raw).unwrap().hit_index.is_none());
    let mut big = String::from("flowchart LR\n");
    for i in 0..530 {
        big.push_str(&format!("N{i}[X{i}]\n"));
    }
    assert_eq!(
        render_mermaid(&big, true)
            .unwrap()
            .hit_index
            .unwrap()
            .boxes
            .len(),
        MAX_HIT_BOXES
    );
}

#[test]
fn click_to_focus_drag_hysteresis_and_stage_height_contract() {
    let (mut vp, mut inter) = (ZoomPanState::fit(), StageInteractionState::default());
    let (v0, _) = compute_artifact_stage_plan(vp, Some(524.0), 640.0, 524.0, (1800.0, 400.0), 1.5);
    assert!(v0.stage_h < 150.0);

    vp.begin_drag(200.0, 80.0);
    inter.begin_press(200.0, 80.0);
    assert!(!inter.record_move_during_press(202.0, 82.0));
    vp.update_drag(202.0, 82.0, 1800.0, 400.0, 524.0, v0.stage_h);
    assert!(vp.fit_mode && !vp.has_drag_moved() && !inter.end_press());
    vp.end_drag();

    let next_h = artifact_stage_height(400.0, 640.0);
    assert!(next_h > 400.0);
    vp.focus_point_at_100(1500.0, 200.0, 1800.0, 400.0, 524.0, next_h);
    assert!(!vp.fit_mode && (vp.zoom - 1.0).abs() < 1e-4 && vp.pan_x < -500.0);

    vp.reset_fit();
    assert!(vp.fit_mode && (vp.pan_x, vp.pan_y) == (0.0, 0.0));
    vp.begin_drag(200.0, 80.0);
    inter.begin_press(200.0, 80.0);
    assert!(inter.record_move_during_press(216.0, 80.0));
    vp.update_drag(216.0, 80.0, 1800.0, 400.0, 524.0, v0.stage_h);
    assert!(!vp.fit_mode && vp.has_drag_moved() && inter.end_press() && vp.pan_x > 10.0);
}

#[test]
fn callout_clamping_and_subgraph_lod_non_overlap_contract() {
    assert!(should_show_hover_callout(
        (CALLOUT_MAX_FONT_CSS_PX - 0.01) / DIAGRAM_NATURAL_FONT_PX
    ));
    assert!(!should_show_hover_callout(
        CALLOUT_MAX_FONT_CSS_PX / DIAGRAM_NATURAL_FONT_PX
    ));
    for &(sw, sh) in &[(1056.0f32, 680.0f32), (320.0, 260.0)] {
        for &(cx, cy) in &[
            (0.0, 0.0),
            (sw, 0.0),
            (0.0, sh),
            (sw, sh),
            (sw * 0.5, sh * 0.5),
        ] {
            let (x, y, w, h) = compute_callout_rect((cx, cy), (sw, sh), (260.0, 110.0));
            assert!(
                x >= CALLOUT_MARGIN_PX - 1e-3
                    && y >= CALLOUT_MARGIN_PX - 1e-3
                    && x + w <= sw - CALLOUT_MARGIN_PX + 1e-3
                    && y + h <= sh - CALLOUT_MARGIN_PX + 1e-3
            );
        }
    }

    let mut subgraphs: Vec<_> = (0..30)
        .map(|i| {
            mk_sub(
                (
                    ((i % 6) as f32) * 300.0,
                    ((i / 6) as f32) * 200.0,
                    260.0,
                    160.0,
                ),
                format!("Cluster {i}"),
            )
        })
        .collect();
    subgraphs.push(mk_sub((2.0, 2.0, 220.0, 140.0), "Nested".into()));
    subgraphs.push(mk_sub((1850.0, 0.0, 60.0, 40.0), "Tiny".into()));
    let hi = DiagramHitIndex {
        viewbox: (0.0, 0.0, 2000.0, 1200.0),
        boxes: Vec::new(),
        subgraphs,
    };
    assert!(
        hi.visible_subgraph_lod_badges(SUBGRAPH_LOD_SCALE_THRESHOLD, (900.0, 540.0))
            .is_empty()
    );
    let badges = hi.visible_subgraph_lod_badges(0.35, (700.0, 420.0));
    assert_eq!(badges.len(), MAX_SUBGRAPH_LOD_BADGES);
    assert!(
        !badges
            .iter()
            .any(|b| b.label == "Tiny" || b.label == "Nested")
    );
    for (i, a) in badges.iter().enumerate() {
        for b in &badges[i + 1..] {
            let (aw, bw) = (
                (a.label.len() as f32 * 6.4 + 14.0).min(a.max_w),
                (b.label.len() as f32 * 6.4 + 14.0).min(b.max_w),
            );
            assert!(!(a.x < b.x + bw && a.x + aw > b.x && a.y < b.y + 18.0 && a.y + 18.0 > b.y));
        }
    }
}

#[gpui::test]
fn chatgpt_minimal_toolbar_no_fit_w_contract(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    cx.background_executor.allow_parking();
    let root = std::env::temp_dir().join(format!("sage-fit3-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let rt = sage_gpui::runtime::BackendRuntime::open_in(root.join("profile")).unwrap();
    let wb = cx.new(|_| sage_gpui::state::WorkbenchState::new(rt));

    let mut wide = String::from("flowchart LR\n");
    for i in 0..16 {
        wide.push_str(&format!(
            "N{i}[Service Node {i}] --> N{}[Service Node {}]\n",
            i + 1,
            i + 1
        ));
    }
    let hi = Arc::clone(
        render_mermaid(&wide, true)
            .unwrap()
            .hit_index
            .as_ref()
            .unwrap(),
    );
    let svg = cx.update(|cx| cx.svg_renderer());
    let ri =
        sage_gpui::mermaid::rasterize_diagram_for_lightbox(&wide, false, true, 1.0, &svg).unwrap();

    struct Host(gpui::Entity<sage_gpui::state::WorkbenchState>, String);
    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _, div};
            let p = self.0.read(cx).palette();
            div()
                .w(px(620.0))
                .h(px(900.0))
                .flex()
                .flex_col()
                .child(render_mermaid_card("inl", &self.1, self.0.clone(), &p))
                .child(render_diagram_canvas_with_options(
                    DiagramCanvasOptions::artifact_pane("art", &self.1, false, "Arch"),
                    self.0.clone(),
                    &p,
                ))
        }
    }
    let (st_h, src_h) = (wb.clone(), wide.clone());
    let (_, vcx) = cx.add_window_view(move |_, _| Host(st_h, src_h));
    let step = |vcx: &mut gpui::VisualTestContext, n: usize| {
        for _ in 0..n {
            vcx.run_until_parked();
            vcx.update(|w, cx| {
                w.refresh();
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
        }
    };
    step(vcx, 8);
    assert!(vcx.debug_bounds("inl-zout").is_none() && vcx.debug_bounds("inl-zfit").is_none());
    for sel in ["art-zout", "art-zpct", "art-zin", "art-zfit"] {
        assert!(vcx.debug_bounds(sel).is_some(), "missing {sel}");
    }
    assert!(vcx.debug_bounds("art-zfitw").is_none() && vcx.debug_bounds("art-fit-w").is_none());

    let fit_pt = vcx.debug_bounds("art-zfit").unwrap().center();
    vcx.simulate_click(fit_pt, Modifiers::none());
    step(vcx, 3);
    let img_b = vcx.debug_bounds("art-stage-img").unwrap();
    let hb = hi
        .boxes
        .iter()
        .find(|b| b.kind == HitBoxKind::Node)
        .unwrap();
    let (vx, vy, vw, vh) = hi.viewbox;
    let hx =
        f32::from(img_b.origin.x) + ((hb.x + hb.w * 0.5 - vx) / vw) * f32::from(img_b.size.width);
    let hy =
        f32::from(img_b.origin.y) + ((hb.y + hb.h * 0.5 - vy) / vh) * f32::from(img_b.size.height);
    let pt = point(px(hx), px(hy));
    vcx.simulate_mouse_move(pt, None, Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("diag-hover-callout").is_some()
            && vcx.debug_bounds("diag-hover-callout-hint").is_some()
    );
    vcx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::none());
    step(vcx, 3);
    let focused_w = f32::from(vcx.debug_bounds("art-stage-img").unwrap().size.width);
    assert!(
        focused_w > f32::from(img_b.size.width) * 1.5
            && vcx.debug_bounds("diag-hover-callout").is_none()
    );

    wb.update(vcx, |s, cx| {
        s.open_lightbox(
            vec![sage_gpui::state::LightboxImageItem {
                label: "Flowchart".into(),
                caption: String::new(),
                data_url: None,
                resource: None,
                decoded: None,
                render_image: Some(ri),
                diagram_source: Some((wide.clone(), false)),
                text_overlay: None,
                hit_index: Some(hi),
            }],
            0,
            cx,
        );
    });
    let st_lb = wb.clone();
    let (_, lb_cx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_lb, w, cx));
    lb_cx.update(|w, cx| w.draw(cx).clear(cx));
    for sel in ["lb-zout", "lb-zpct", "lb-zin", "lb-zfit"] {
        assert!(lb_cx.debug_bounds(sel).is_some(), "lightbox missing {sel}");
    }
    assert!(lb_cx.debug_bounds("lb-zfitw").is_none() && lb_cx.debug_bounds("lb-fit-w").is_none());
    let _ = std::fs::remove_dir_all(&root);
}
