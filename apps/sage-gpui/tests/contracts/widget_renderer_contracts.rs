use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use gpui_component::Root;
use sage_core::widget_spec::{BarMode, ChartKind, ChartPoint, ChartSeries};
use sage_gpui::popover::PopoverDismissRegistry;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::SagePalette;
use sage_gpui::widgets::{
    align_series_rows, build_chart_svg, line_area_domain, parse_cell_num,
    render_streaming_widget_artifact, render_widget_artifact, supports_png_export,
};
use sage_test_support::TestTempDir;
use serde_json::json;

struct Widget {
    source: String,
    state: Entity<WorkbenchState>,
}

impl Render for Widget {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = SagePalette::dark();
        let widget = render_widget_artifact("widget", &self.source, self.state.clone(), &palette);
        div().w(px(520.)).h_full().child(widget)
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn shown(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.debug_bounds(selector).is_some()
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(bounds.center(), Modifiers::none());
    settle(vcx);
}

#[gpui::test]
fn a_widget_works_without_running_anything_and_a_broken_one_says_so(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-widget");
    let state = cx.new(|_| {
        let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
        let mut state = WorkbenchState::new(runtime);
        state.active_chat_id = Some("chat".into());
        state
    });
    let points = json!([{ "label": "A", "value": 10.0 }, { "label": "B", "value": 20.0 }]);
    let chart = |kind| json!({ "type": "chart", "chart_type": kind, "series": [{ "name": kind, "data": points }] });
    let source = json!({
        "title": "Overview",
        "root": {
            "type": "tabs",
            "tabs": [
                {
                    "label": "Charts",
                    "children": [
                        chart("bar"), chart("line"), chart("area"), chart("pie"),
                        { "type": "chart", "chart_type": "bar", "series": [] },
                        { "type": "kpi", "label": "Time", "value": "1.4 ms" },
                        { "type": "progress", "label": "Done", "value": 0.85 }
                    ]
                },
                {
                    "label": "Controls",
                    "children": [
                        { "type": "checklist", "title": "Checks", "items": [{ "id": "a", "label": "Look", "checked": false }] },
                        { "type": "table", "columns": ["Step", "Ms"], "rows": [["Mid", "40"], ["Slow", "120"], ["Fast", "1.4"]] },
                        { "type": "action_button", "label": "Go on", "prompt": "Measure it again." }
                    ]
                }
            ]
        }
    });
    let mut widget = None;
    let window = cx.add_window(|window, cx| {
        let new = cx.new(|_| Widget {
            source: source.to_string(),
            state: state.clone(),
        });
        widget = Some(new.clone());
        Root::new(new, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(size(px(640.), px(1400.)));
    settle(vcx);
    assert!(shown(vcx, "widget-chart-empty"));
    for chart in 0..4 {
        let chart = format!("widget-chart-widget-0.t0.{chart}").leak();
        assert!(shown(vcx, chart), "{chart}");
    }

    click(vcx, "widget-tab-0-1");
    assert!(shown(vcx, "widget-tab-panel-1") && !shown(vcx, "widget-tab-panel-0"));
    click(vcx, "widget-chk-0.t1.0-a");
    assert!(shown(vcx, "widget-chk-count-1-of-1"));
    click(vcx, "widget-chk-0.t1.0-a");
    assert!(shown(vcx, "widget-chk-count-0-of-1"));
    assert!(shown(vcx, "widget-tbl-0.t1.1-r0-src-0"));
    click(vcx, "widget-tbl-sort-0.t1.1-1");
    assert!(shown(vcx, "widget-tbl-0.t1.1-r0-src-2"));
    click(vcx, "widget-tbl-sort-0.t1.1-1");
    assert!(shown(vcx, "widget-tbl-0.t1.1-r0-src-1"));
    click(vcx, "widget-action-0.t1.2");
    state.read_with(vcx, |state, _| {
        let draft = state.composer_drafts.get("chat").map(String::as_str);
        assert_eq!(draft, Some("Measure it again."), "written, not sent");
    });

    widget.unwrap().update(vcx, |widget, cx| {
        widget.source = "{ not valid json".into();
        cx.notify();
    });
    settle(vcx);
    assert!(shown(vcx, "rp-widget-error"));
}

#[gpui::test]
fn widget_v2_renders_all_seven_charts_virtual_table_reactive_filters_and_streaming(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-widget-v2");
    let state = cx.new(|_| {
        let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
        let mut state = WorkbenchState::new(runtime);
        state.active_chat_id = Some("chat".into());
        state
    });
    let big_rows: Vec<_> = (0..350usize)
        .map(|i| {
            let region = if i.is_multiple_of(2) { "NA" } else { "EMEA" };
            json!([region, format!("Acct-{i}"), format!("{}", 100 + i)])
        })
        .collect();
    let source = json!({
        "title": "SaaS Dashboard",
        "root": {
            "type": "stack",
            "children": [
                { "type": "select", "bind_key": "region", "label": "Region", "options": ["All regions", "NA", "EMEA"], "default": "All regions" },
                { "type": "slider", "bind_key": "scale", "label": "Scale", "min": 1.0, "max": 2.0, "step": 0.5, "default": 1.0, "unit": "x" },
                { "type": "toggle", "bind_key": "forecast", "label": "Show Q5", "default": true },
                {
                    "type": "kpi", "label": "ARR",
                    "compute": {
                        "op": "sum", "filter_key": "region", "scale_key": "scale", "prefix": "$", "compact": true,
                        "values": [{"value": 1200000.0, "group": "NA"}, {"value": 800000.0, "group": "EMEA"}]
                    }
                },
                {
                    "type": "chart", "chart_type": "bar", "bar_mode": "grouped", "filter_key": "region", "toggle_series_key": "forecast",
                    "series": [
                        { "name": "Actual", "data": [{ "label": "Q1", "value": 100.0, "group": "NA" }, { "label": "Q1", "value": 60.0, "group": "EMEA" }] },
                        { "name": "Plan", "optional": true, "data": [{ "label": "Q1", "value": 90.0, "group": "NA" }] }
                    ]
                },
                {
                    "type": "chart", "chart_type": "pie", "inner_radius": 0.62, "center_label": "Total",
                    "series": [{ "name": "Plan", "data": [{ "label": "Enterprise", "value": 300.0 }, { "label": "Pro", "value": 210.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "radar",
                    "series": [{ "name": "Metrics", "data": [{ "label": "FPS", "value": 120.0 }, { "label": "RAM", "value": 95.0 }, { "label": "UX", "value": 98.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "candlestick",
                    "series": [{ "name": "OHLC", "data": [{ "label": "D1", "open": 10.0, "high": 15.0, "low": 9.0, "close": 14.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "sankey",
                    "series": [{ "name": "Flow", "data": [{ "label": "Web", "target": "API", "value": 100.0 }, { "label": "API", "target": "DB", "value": 80.0 }] }]
                },
                {
                    "type": "table", "caption": "Accounts", "columns": ["Region", "Account", "ARR"], "rows": big_rows,
                    "filter_by": [{ "column": "Region", "bind_key": "region", "mode": "equals" }]
                }
            ]
        }
    });
    let window = cx.add_window(|window, cx| {
        let new = cx.new(|_| Widget {
            source: source.to_string(),
            state: state.clone(),
        });
        Root::new(new, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(size(px(640.), px(2200.)));
    settle(vcx);
    assert!(shown(vcx, "rp-widget-root"));
    assert!(shown(vcx, "widget-tbl-count-0.9-350"));
    for idx in 4..=8 {
        let sel = format!("widget-chart-widget-0.{idx}").leak();
        assert!(shown(vcx, sel), "{sel}");
    }
    click(vcx, "widget-select-region");
    assert!(shown(vcx, "widget-select-opt-region-2"));
    vcx.update(|_, cx| assert!(PopoverDismissRegistry::dismiss_all(cx)));
    settle(vcx);
    assert!(!shown(vcx, "widget-select-opt-region-2"));

    click(vcx, "widget-select-region");
    assert!(shown(vcx, "widget-select-opt-region-2"));
    vcx.simulate_click(point(px(12.), px(12.)), Modifiers::none());
    settle(vcx);
    assert!(!shown(vcx, "widget-select-opt-region-2"));

    click(vcx, "widget-select-region");
    click(vcx, "widget-select-opt-region-2");
    assert!(shown(vcx, "widget-tbl-count-0.9-175"));
    click(vcx, "widget-slider-inc-scale");
    click(vcx, "widget-toggle-forecast");
    assert!(shown(vcx, "rp-widget-root"));

    for (kind, supported) in [
        (ChartKind::Bar, true),
        (ChartKind::Line, true),
        (ChartKind::Area, true),
        (ChartKind::Pie, true),
        (ChartKind::Radar, false),
        (ChartKind::Candlestick, false),
        (ChartKind::Sankey, false),
    ] {
        assert_eq!(supports_png_export(kind), supported, "{kind:?}");
    }
    let pt = |label: &str, value: f64| ChartPoint {
        label: label.into(),
        value,
        open: None,
        high: None,
        low: None,
        close: None,
        target: None,
        group: None,
        optional: None,
        tone: None,
    };
    let p = SagePalette::dark();
    let single_pie = build_chart_svg(
        ChartKind::Pie,
        BarMode::Grouped,
        0.5,
        "Only",
        &[(
            ChartSeries {
                name: "S".into(),
                data: vec![pt("Solo", 42.0)],
                tone: None,
                group: None,
                optional: None,
            },
            p.accent,
        )],
        &[],
        p,
    );
    assert!(single_pie.contains("<circle cx="));
    let neg_line = build_chart_svg(
        ChartKind::Line,
        BarMode::Grouped,
        0.0,
        "Delta",
        &[
            (
                ChartSeries {
                    name: "A".into(),
                    data: vec![pt("Q1", 10.0), pt("Q2", -20.0), pt("Q3", 30.0)],
                    tone: None,
                    group: None,
                    optional: None,
                },
                p.accent,
            ),
            (
                ChartSeries {
                    name: "B".into(),
                    data: vec![pt("Q3", 15.0)],
                    tone: None,
                    group: None,
                    optional: None,
                },
                p.success,
            ),
        ],
        &[],
        p,
    );
    assert!(neg_line.contains(">-20<"));
    let second_dot = neg_line.rsplit("<circle cx=\"").next().unwrap();
    let second_x: f32 = second_dot.split('"').next().unwrap().parse().unwrap();
    assert!(
        second_x > 400.0,
        "Q3 point must align at Q3 x, got {second_x}"
    );

    struct StreamingWidget(Entity<WorkbenchState>);
    impl Render for StreamingWidget {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = SagePalette::dark();
            let raw = r#"{"title":"Stream","root":{"type":"stack","children":[{"type":"kpi","label":"Live","value":"$2.6M"},{"type":"chart","chart_type":"bar","ser"#;
            div()
                .w(px(480.))
                .h_full()
                .child(render_streaming_widget_artifact(
                    "s1",
                    raw,
                    self.0.clone(),
                    &p,
                ))
        }
    }
    let sw = cx
        .add_window(|window, cx| Root::new(cx.new(|_| StreamingWidget(state.clone())), window, cx));
    let svcx = &mut VisualTestContext::from_window(sw.into(), cx);
    settle(svcx);
    assert!(shown(svcx, "rp-widget-streaming"));
    assert!(!shown(svcx, "rp-widget-error"));

    let s_a = ChartSeries {
        name: "A".into(),
        data: vec![pt("Jan", 10.0), pt("Feb", 20.0), pt("Apr", 40.0)],
        tone: None,
        group: None,
        optional: None,
    };
    let s_b = ChartSeries {
        name: "B".into(),
        data: vec![
            pt("Jan", 30.0),
            pt("Feb", 35.0),
            pt("Mar", 38.0),
            pt("Apr", 42.0),
        ],
        tone: None,
        group: None,
        optional: None,
    };
    assert_eq!(
        align_series_rows(&[&s_a, &s_b]),
        vec![
            ("Jan".into(), vec![Some(10.0), Some(30.0)]),
            ("Feb".into(), vec![Some(20.0), Some(35.0)]),
            ("Mar".into(), vec![None, Some(38.0)]),
            ("Apr".into(), vec![Some(40.0), Some(42.0)]),
        ]
    );
    let dup = ChartSeries {
        name: "D".into(),
        data: vec![pt("Mon", 10.0), pt("Mon", 5.0)],
        tone: None,
        group: None,
        optional: None,
    };
    assert_eq!(
        align_series_rows(&[&dup]),
        vec![("Mon".into(), vec![Some(15.0)])]
    );
    let late_a = ChartSeries {
        name: "A".into(),
        data: vec![pt("Mar", 30.0), pt("Apr", 40.0)],
        tone: None,
        group: None,
        optional: None,
    };
    let full_b = ChartSeries {
        name: "B".into(),
        data: vec![
            pt("Jan", 10.0),
            pt("Feb", 20.0),
            pt("Mar", 35.0),
            pt("Apr", 45.0),
        ],
        tone: None,
        group: None,
        optional: None,
    };
    assert_eq!(
        align_series_rows(&[&late_a, &full_b])
            .iter()
            .map(|(l, _)| l.as_str())
            .collect::<Vec<_>>(),
        ["Jan", "Feb", "Mar", "Apr"]
    );
    let neg_area = vec![
        ("Q1".into(), vec![Some(-45.0)]),
        ("Q2".into(), vec![Some(-40.0)]),
    ];
    assert_eq!(line_area_domain(&neg_area, true), (-45.0, 0.0));
    let svg_gap = build_chart_svg(
        ChartKind::Line,
        BarMode::Grouped,
        0.0,
        "Gap",
        &[(s_a.clone(), p.accent), (s_b.clone(), p.success)],
        &[],
        p,
    );
    let mar_x = svg_gap.find(">Mar<").unwrap();
    let apr_x = svg_gap.find(">Apr<").unwrap();
    assert!(mar_x < apr_x, "SVG labels must stay Jan, Feb, Mar, Apr");
    assert_eq!(svg_gap.matches("<polyline ").count(), 2);
    assert_eq!(svg_gap.matches("<circle ").count(), 7);
    let svg_sum = build_chart_svg(
        ChartKind::Bar,
        BarMode::Grouped,
        0.0,
        "Sum",
        &[(dup.clone(), p.accent)],
        &[],
        p,
    );
    assert!(svg_sum.contains(">15<"), "SVG bar must sum Mon 10 + 5 = 15");
    let ordered: Vec<String> = ["Jan", "Feb", "Mar", "Apr", "May", "Jun"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let forecast = ChartSeries {
        name: "Forecast".into(),
        data: vec![pt("Apr", 40.0), pt("May", 45.0), pt("Jun", 50.0)],
        tone: None,
        group: None,
        optional: None,
    };
    let actual = ChartSeries {
        name: "Actual".into(),
        data: vec![pt("Jan", 10.0), pt("Feb", 20.0), pt("Mar", 30.0)],
        tone: None,
        group: None,
        optional: None,
    };
    let csv_svg = build_chart_svg(
        ChartKind::Line,
        BarMode::Grouped,
        0.0,
        "CSV",
        &[(forecast, p.accent), (actual, p.success)],
        &ordered,
        p,
    );
    assert!(csv_svg.find(">Jan<").unwrap() < csv_svg.find(">Apr<").unwrap());
    for (raw, want) in [
        ("5m", None),
        ("5M", Some(5_000_000.0)),
        ("-$40.00", Some(-40.0)),
        ("(300)", Some(-300.0)),
    ] {
        assert_eq!(parse_cell_num(raw), want, "{raw}");
    }
}

#[gpui::test]
fn widget_block_annotations_and_selectable_prose_target_innermost_block_and_focus_badges(
    cx: &mut TestAppContext,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{MouseButton, ScrollHandle};
    use sage_core::artifacts::{ArtifactAnnotation, format_widget_anchor};
    use sage_gpui::agent::annotations::compose_annotations_feedback;
    use sage_gpui::agent::selectable_md::{
        AnnotationMarks, SelectionCapture, SelectionScope, pane_scope_container,
    };
    use sage_gpui::widgets::{
        AnnotatedWidgetBlock, WidgetAnnotationHooks, WidgetBlockHit,
        render_widget_artifact_with_annotations,
    };

    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-widget-ann");
    let state = cx.new(|_| {
        let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
        let mut state = WorkbenchState::new(runtime);
        state.active_chat_id = Some("chat".into());
        state
    });
    let hits: Rc<RefCell<Vec<WidgetBlockHit>>> = Rc::default();
    let focused: Rc<RefCell<Vec<String>>> = Rc::default();
    let captured: Rc<RefCell<Option<SelectionCapture>>> = Rc::default();
    let hooks = WidgetAnnotationHooks {
        annotated_blocks: Arc::new(vec![AnnotatedWidgetBlock {
            id: "ann-kpi".into(),
            path: "0.0".into(),
            comment: "Check p99".into(),
        }]),
        text_marks: AnnotationMarks {
            marks: Arc::new(Vec::new()),
            on_click: Arc::new(|_, _, _| {}),
        },
        scroll: ScrollHandle::new(),
        on_selection: {
            let captured = Rc::clone(&captured);
            Rc::new(move |cap, _, _| *captured.borrow_mut() = cap)
        },
        on_annotate_block: {
            let hits = Rc::clone(&hits);
            Rc::new(move |hit, _, _| hits.borrow_mut().push(hit))
        },
        on_focus: {
            let focused = Rc::clone(&focused);
            Rc::new(move |id, _, _| focused.borrow_mut().push(id))
        },
    };
    let source = json!({
        "title": "Overview",
        "subtitle": "Executive brief",
        "root": {
            "type": "card",
            "title": "Performance",
            "children": [
                { "type": "kpi", "label": "Latency", "value": "12ms" },
                { "type": "text", "content": "Key findings paragraph for review." },
                {
                    "type": "chart",
                    "chart_type": "bar",
                    "title": "Throughput",
                    "series": [{ "name": "req", "data": [{ "label": "A", "value": 10.0 }] }]
                },
                {
                    "type": "table",
                    "caption": "Steps",
                    "columns": ["Name", "Ms"],
                    "rows": [["Init", "4"]]
                }
            ]
        }
    });

    struct AnnotatedWidget {
        source: String,
        state: Entity<WorkbenchState>,
        hooks: WidgetAnnotationHooks,
    }
    impl Render for AnnotatedWidget {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let palette = SagePalette::dark();
            let widget = render_widget_artifact_with_annotations(
                "widget",
                &self.source,
                self.state.clone(),
                Some(self.hooks.clone()),
                &palette,
            );
            pane_scope_container(
                "test-widget-scope",
                SelectionScope::ArtifactPane,
                Some(self.hooks.on_selection.clone()),
            )
            .w(px(560.))
            .h_full()
            .p(px(12.))
            .child(widget)
        }
    }

    let window = cx.add_window(|window, cx| {
        let view = cx.new(|_| AnnotatedWidget {
            source: source.to_string(),
            state: state.clone(),
            hooks: hooks.clone(),
        });
        Root::new(view, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(size(px(640.), px(1200.)));
    settle(vcx);

    assert!(shown(vcx, "widget-comment-count-0.0"));
    click(vcx, "widget-comment-count-0.0");
    assert_eq!(*focused.borrow(), vec!["ann-kpi".to_owned()]);

    let kpi = vcx.debug_bounds("widget-blk-0.0").expect("nested kpi");
    vcx.simulate_mouse_down(kpi.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(kpi.center(), MouseButton::Right, Modifiers::none());
    settle(vcx);
    assert_eq!(
        hits.borrow().len(),
        1,
        "right-click must not bubble to Card"
    );
    assert_eq!(hits.borrow()[0].block_kind, "Metric");
    assert_eq!(hits.borrow()[0].path, "0.0");

    for (blk, btn, want_kind, want_path, want_label) in [
        (
            "widget-blk-0.2",
            "widget-comment-0.2",
            "Chart",
            "0.2",
            "Throughput",
        ),
        (
            "widget-blk-0.3",
            "widget-comment-0.3",
            "Table",
            "0.3",
            "Steps",
        ),
    ] {
        let area = vcx.debug_bounds(blk).expect(blk);
        vcx.simulate_mouse_move(area.center(), None, Modifiers::none());
        settle(vcx);
        click(vcx, btn);
        let last = hits.borrow().last().cloned().expect("block hit");
        assert_eq!(
            (last.block_kind, last.path.as_str(), last.label.as_str()),
            (want_kind, want_path, want_label)
        );
    }

    let text_box = vcx.debug_bounds("widget-blk-0.1").expect("text block");
    let start = point(text_box.left() + px(1.), text_box.center().y);
    let end = point(text_box.left() + px(120.), text_box.center().y);
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    let sel = captured.borrow().clone().expect("widget prose selection");
    assert_eq!(sel.scope, SelectionScope::ArtifactPane);
    assert!(
        sel.selected_text.contains("Key"),
        "expected selected widget prose, got {:?}",
        sel.selected_text
    );

    let feedback = compose_annotations_feedback(
        "Overview",
        Some("dash"),
        &[ArtifactAnnotation {
            id: "ann-kpi".into(),
            project_id: "p1".into(),
            chat_id: "chat".into(),
            artifact_id: "dash".into(),
            version: 1,
            quote: "Latency: 12ms".into(),
            anchor: format_widget_anchor("Metric", "0.0", Some("Latency")),
            anchor_kind: "widget".into(),
            anchor_json: None,
            comment: "Check p99".into(),
            resolved: false,
            created_at: 1,
            resolved_at: None,
        }],
    )
    .expect("widget feedback");
    assert!(feedback.contains("Metric: Latency"), "{feedback}");
}
