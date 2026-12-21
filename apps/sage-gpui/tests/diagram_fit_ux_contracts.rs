//! Black-box contract tests for `DIAGRAM-FIT-3`:
//! 1. `DiagramHitIndex` extraction, priority, negative viewBox, subgraph click point, and 512 cap.
//! 2. Fit-mode drag non-snap (< 0.25), single 4 px hysteresis, exact focus centering, and stage height.
//! 3. Bounded CJK/long callout clamping (< 9.5 CSS px) and non-overlapping CJK LOD badges (< 0.45, <= 24).
//! 4. Minimal 4-control zoom pill (verified via real pill width, zero `Fit W`) + stage handler contracts.

use std::sync::Arc;

use gpui::{
    AppContext as _, Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
    point, px, size,
};
use sage_gpui::mermaid::hit_index::*;
use sage_gpui::mermaid::stage_interactions::*;
use sage_gpui::mermaid::*;

fn bx(x: f32, y: f32, w: f32, h: f32, t: &str, p: Option<&str>, k: HitBoxKind) -> DiagramHitBox {
    DiagramHitBox {
        x,
        y,
        w,
        h,
        title: t.into(),
        parent_subgraph: p.map(str::to_owned),
        kind: k,
    }
}

fn sb(x: f32, y: f32, w: f32, h: f32, label: impl Into<String>) -> DiagramSubgraphBadge {
    DiagramSubgraphBadge {
        x,
        y,
        w,
        h,
        label: label.into(),
    }
}

#[test]
fn hit_index_extraction_priority_and_bounds_cap_contract() {
    let flow = "flowchart LR\nsubgraph Outer[\"Platform\"]\nsubgraph Inner[\"Core Auth\"]\nA[Validate Token] -->|\"verify\"| B[Session Store]\nend\nend\n";
    let seq = "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nNote over U,S: TLS Handshake\nU->>S: Login Request\n";
    let c4 = "C4Context\nEnterprise_Boundary(b0, \"Cloud\") {\nPerson(u, \"Customer\", \"Web user\")\nSystem(s, \"Sage API\", \"Rust service\")\n}\nRel(u, s, \"Uses\")\n";
    for (i, (src, neg, needle, parent)) in [
        (flow, false, "Validate Token", Some("Core Auth")),
        (seq, true, "TLS Handshake", None),
        (c4, true, "Sage API", Some("Cloud")),
    ]
    .into_iter()
    .enumerate()
    {
        let hi = render_mermaid(src, true).unwrap().hit_index.unwrap();
        assert!(hi.estimated_bytes() > 0 && hi.boxes.len() <= MAX_HIT_BOXES);
        assert!(hi.subgraphs.len() <= MAX_SUBGRAPH_LOD_BADGES);
        assert!(!neg || hi.viewbox.0 < 0.0 || hi.viewbox.1 < 0.0, "case {i}");
        let t = hi.boxes.iter().find(|b| b.title.contains(needle)).unwrap();
        if let Some(p) = parent {
            assert_eq!(t.parent_subgraph.as_deref(), Some(p), "case {i}");
        }
        assert!(
            pointer_to_svg_point((39.0, 24.0), (40.0, 24.0), (600.0, 300.0), hi.viewbox).is_none()
        );
        assert_eq!(
            hi.hit_test(t.x + t.w * 0.5, t.y + t.h * 0.5)
                .unwrap()
                .1
                .title,
            t.title
        );
    }

    use HitBoxKind::{EdgeLabel, Node, Subgraph};
    let synth = DiagramHitIndex {
        viewbox: (0.0, 0.0, 200.0, 200.0),
        boxes: vec![
            bx(0.0, 0.0, 200.0, 200.0, "Outer", None, Subgraph),
            bx(10.0, 10.0, 100.0, 100.0, "Inner", Some("Outer"), Subgraph),
            bx(20.0, 20.0, 60.0, 30.0, "Edge", Some("Inner"), EdgeLabel),
            bx(30.0, 25.0, 20.0, 20.0, "Node", Some("Inner"), Node),
        ],
        subgraphs: Vec::new(),
    };
    for (x, y, e) in [
        (35.0, 35.0, "Node"),
        (25.0, 35.0, "Edge"),
        (15.0, 15.0, "Inner"),
        (190.0, 190.0, "Outer"),
    ] {
        assert_eq!(synth.hit_test(x, y).unwrap().1.title, e);
    }
    let ib = Some(Bounds::new(
        point(px(0.0), px(0.0)),
        size(px(200.0), px(200.0)),
    ));
    let c1 = hit_intrinsic_center_at(&synth, ib, (190.0, 180.0), (400.0, 400.0));
    let c2 = hit_intrinsic_center_at(&synth, ib, (32.0, 27.0), (400.0, 400.0));
    assert_eq!((c1, c2), (Some((380.0, 360.0)), Some((80.0, 70.0))));

    let raw = "<svg viewBox=\"0 0 100 50\"><rect width=\"100\" height=\"50\"/></svg>";
    assert!(render_svg_diagram(raw).unwrap().hit_index.is_none());
    let big = format!(
        "flowchart LR\nsubgraph G0[\"Root Cluster\"]\n{}end\n",
        (0..530)
            .map(|i| format!("N{i}[X{i}]\n"))
            .collect::<String>()
    );
    let big_hi = render_mermaid(&big, true).unwrap().hit_index.unwrap();
    assert!(
        big_hi.boxes.len() == MAX_HIT_BOXES
            && big_hi.boxes.iter().any(|b| b.kind == HitBoxKind::Subgraph)
    );
}

#[test]
fn click_to_focus_drag_hysteresis_and_stage_height_contract() {
    let mut vp = ZoomPanState::fit();
    let (v0, _) = compute_artifact_stage_plan(vp, Some(524.0), 640.0, 524.0, (6000.0, 800.0), 1.5);
    assert!(v0.stage_h < 150.0);

    vp.begin_drag(200.0, 80.0);
    vp.update_drag(202.0, 82.0, 6000.0, 800.0, 524.0, v0.stage_h);
    assert!(vp.fit_mode && !vp.has_drag_moved() && (vp.pan_x, vp.pan_y) == (0.0, 0.0));
    vp.update_drag(240.0, 80.0, 6000.0, 800.0, 524.0, v0.stage_h);
    assert!(
        vp.fit_mode && vp.has_drag_moved() && (vp.pan_x, vp.pan_y) == (0.0, 0.0) && vp.zoom == 1.0
    );
    vp.end_drag();

    let (h1, h2) = (
        artifact_stage_height(400.0, 640.0),
        artifact_stage_height(900.0, 640.0),
    );
    assert_eq!((h1, h2), (424.0, 640.0));
    vp.focus_point_at_100(1200.0, 200.0, 1800.0, 400.0, 524.0, 424.0);
    assert!(!vp.fit_mode && (vp.zoom - 1.0).abs() < 1e-4);
    assert!((1200.0 - 900.0 + vp.pan_x).abs() < 1e-2 && vp.pan_y.abs() < 1e-2);

    let px0 = vp.pan_x;
    vp.begin_drag(200.0, 80.0);
    vp.update_drag(202.0, 80.0, 1800.0, 400.0, 524.0, 424.0);
    assert!(!vp.has_drag_moved() && (vp.pan_x - px0).abs() < 1e-4);
    vp.update_drag(224.0, 80.0, 1800.0, 400.0, 524.0, 424.0);
    assert!(vp.has_drag_moved() && (vp.pan_x - px0) > 15.0);
    vp.end_drag();
}

#[test]
fn callout_clamping_and_subgraph_lod_non_overlap_contract() {
    let fpx = DIAGRAM_NATURAL_FONT_PX;
    assert!(should_show_hover_callout(
        (CALLOUT_MAX_FONT_CSS_PX - 0.01) / fpx
    ));
    assert!(!should_show_hover_callout(CALLOUT_MAX_FONT_CSS_PX / fpx));

    let txt = "平台核心认证服务长描述文本检查折行截断\n".repeat(10);
    let long_cjk = bx(
        0.0,
        0.0,
        40.0,
        20.0,
        &txt,
        Some("企业边界"),
        HitBoxKind::Node,
    );
    let m = CALLOUT_MARGIN_PX;
    for (sw, sh) in [(1056.0f32, 680.0f32), (520.0, 135.0), (320.0, 260.0)] {
        let cap_h = (sh - 16.0).clamp(48.0, CALLOUT_MAX_HEIGHT_PX);
        for (cx, cy) in [
            (0.0, 0.0),
            (sw, 0.0),
            (0.0, sh),
            (sw, sh),
            (sw * 0.5, sh * 0.5),
        ] {
            let ((x, y, w, h), lines) = layout_callout_card(&long_cjk, (cx, cy), (sw, sh), true);
            assert!(h <= cap_h + 1e-3 && !lines.is_empty() && lines.len() <= 6);
            assert!(
                x >= m - 1e-3 && y >= m - 1e-3 && x + w <= sw - m + 1e-3 && y + h <= sh - m + 1e-3
            );
            assert_eq!(
                compute_callout_rect((cx, cy), (sw, sh), (w, h)),
                (x, y, w, h)
            );
        }
    }

    let mut subs: Vec<_> = (0..30)
        .map(|i| {
            sb(
                (i % 6) as f32 * 300.0,
                (i / 6) as f32 * 200.0,
                260.0,
                160.0,
                format!("C{i}"),
            )
        })
        .collect();
    subs.extend([
        sb(2.0, 2.0, 220.0, 140.0, "Nested"),
        sb(1850.0, 0.0, 60.0, 40.0, "Tiny"),
    ]);
    let hi = DiagramHitIndex {
        viewbox: (0.0, 0.0, 2000.0, 1200.0),
        boxes: Vec::new(),
        subgraphs: subs,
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

    let cjk_hi = DiagramHitIndex {
        viewbox: (0.0, 0.0, 1000.0, 600.0),
        boxes: Vec::new(),
        subgraphs: vec![
            sb(0.0, 0.0, 960.0, 500.0, "平台核心认证服务"),
            sb(220.0, 20.0, 420.0, 300.0, "核心鉴权子域"),
            sb(700.0, 10.0, 280.0, 240.0, "边缘网关路由控制平面"),
        ],
    };
    let cjk = cjk_hi.visible_subgraph_lod_badges(0.35, (350.0, 210.0));
    for (i, a) in cjk.iter().enumerate() {
        assert!(a.x + a.width <= 348.001);
        assert!(cjk[i + 1..].iter().all(|b| {
            !(a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + 18.0 && a.y + 18.0 > b.y)
        }));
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

    let wide = format!(
        "flowchart LR\n{}",
        (0..20)
            .map(|i| format!(
                "N{i}[Service Node {i}] --> N{}[Service Node {}]\n",
                i + 1,
                i + 1
            ))
            .collect::<String>()
    );
    let hi = Arc::clone(
        render_mermaid(&wide, true)
            .unwrap()
            .hit_index
            .as_ref()
            .unwrap(),
    );
    let svg = cx.update(|cx| cx.svg_renderer());
    let ri = rasterize_diagram_for_lightbox(&wide, false, true, 1.0, &svg).unwrap();

    struct Host(gpui::Entity<sage_gpui::state::WorkbenchState>, String);
    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _, div};
            let p = self.0.read(cx).palette();
            let art = DiagramCanvasOptions::artifact_pane("art", &self.1, false, "Arch");
            div()
                .w(px(620.0))
                .h(px(900.0))
                .flex()
                .flex_col()
                .child(render_mermaid_card("inl", &self.1, self.0.clone(), &p))
                .child(render_diagram_canvas_with_options(art, self.0.clone(), &p))
        }
    }
    let (st_h, src_h) = (wb.clone(), wide.clone());
    let (_, vcx) = cx.add_window_view(move |_, _| Host(st_h, src_h));
    let step = |v: &mut gpui::VisualTestContext, n: usize| {
        for _ in 0..n {
            v.run_until_parked();
            v.update(|w, cx| {
                w.refresh();
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
        }
    };
    let check_4 =
        |v: &mut gpui::VisualTestContext, bar_id: &'static str, btns: [&'static str; 4]| {
            let bar = f32::from(v.debug_bounds(bar_id).unwrap().size.width);
            let sum: f32 = btns
                .into_iter()
                .map(|s| f32::from(v.debug_bounds(s).unwrap().size.width))
                .sum();
            assert!(
                (bar - sum).abs() <= 20.0,
                "{bar_id} must hold strictly 4 controls"
            );
        };
    let drag = |v: &mut gpui::VisualTestContext, a: Point<Pixels>, b: Point<Pixels>| {
        v.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
        v.simulate_mouse_move(b, Some(MouseButton::Left), Modifiers::none());
        v.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    };
    let img_w = |v: &mut gpui::VisualTestContext| {
        f32::from(v.debug_bounds("art-stage-img").unwrap().size.width)
    };
    step(vcx, 8);
    assert!(vcx.debug_bounds("inl-zcontrols").is_none());
    check_4(
        vcx,
        "art-zcontrols",
        ["art-zout", "art-zpct", "art-zin", "art-zfit"],
    );

    let fit_pt = vcx.debug_bounds("art-zfit").unwrap().center();
    vcx.simulate_click(fit_pt, Modifiers::none());
    step(vcx, 3);
    let img_b = vcx.debug_bounds("art-stage-img").unwrap();
    let fit_w = f32::from(img_b.size.width);
    let hb = hi
        .boxes
        .iter()
        .find(|b| b.kind == HitBoxKind::Node)
        .unwrap();
    let (vx, vy, vw, vh) = hi.viewbox;
    let hx = f32::from(img_b.origin.x) + ((hb.x + hb.w * 0.5 - vx) / vw) * fit_w;
    let hy =
        f32::from(img_b.origin.y) + ((hb.y + hb.h * 0.5 - vy) / vh) * f32::from(img_b.size.height);
    let pt = point(px(hx), px(hy));

    vcx.simulate_mouse_move(pt, None, Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("diag-hover-callout").is_some()
            && vcx.debug_bounds("diag-hover-callout-hint").is_some()
    );

    let pill_pt = vcx.debug_bounds("art-zcontrols").unwrap().center();
    vcx.simulate_mouse_move(pill_pt, None, Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("diag-hover-callout").is_none());

    // Drag > 12 px in Fit (< 0.25): stays in Fit with zero 25% snap; <= 3 px jitter focuses 100%.
    drag(vcx, pt, point(px(hx + 24.0), px(hy)));
    step(vcx, 3);
    assert!((img_w(vcx) - fit_w).abs() < 1.0);
    drag(vcx, pt, point(px(hx + 2.0), px(hy + 1.0)));
    step(vcx, 3);
    assert!(img_w(vcx) > fit_w * 1.5 && vcx.debug_bounds("diag-hover-callout").is_none());

    // Double-click while zoomed returns to Fit; double-click node in Fit stays focused at 100%.
    let dbl = |v: &mut gpui::VisualTestContext, position: Point<Pixels>| {
        let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 2);
        v.simulate_click(position, modifiers);
        v.simulate_event(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        });
        v.simulate_event(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        });
    };
    let sc = vcx.debug_bounds("art-stage").unwrap().center();
    dbl(vcx, sc);
    step(vcx, 3);
    assert!((img_w(vcx) - fit_w).abs() < 1.0);
    dbl(vcx, pt);
    step(vcx, 3);
    assert!(img_w(vcx) > fit_w * 1.5);

    wb.update(vcx, |s, cx| {
        let item = sage_gpui::state::LightboxImageItem {
            label: "Flowchart".into(),
            caption: String::new(),
            data_url: None,
            resource: None,
            decoded: None,
            render_image: Some(ri),
            diagram_source: Some((wide.clone(), false)),
            text_overlay: None,
            hit_index: Some(hi),
        };
        s.open_lightbox(vec![item], 0, cx);
    });
    let st_lb = wb.clone();
    let (_, lb_cx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_lb, w, cx));
    lb_cx.update(|w, cx| w.draw(cx).clear(cx));
    check_4(
        lb_cx,
        "lb-zcontrols",
        ["lb-zout", "lb-zpct", "lb-zin", "lb-zfit"],
    );
    let _ = std::fs::remove_dir_all(&root);
}
