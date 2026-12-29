use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use gpui_component::Root;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::SagePalette;
use sage_gpui::widgets::{render_streaming_widget_artifact, render_widget_artifact};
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
    // Live local reactive filtering: Region -> EMEA cuts 350 rows to 175 with 0 LLM round-trips.
    click(vcx, "widget-select-region");
    click(vcx, "widget-select-opt-region-2");
    assert!(shown(vcx, "widget-tbl-count-0.9-175"));
    click(vcx, "widget-slider-inc-scale");
    click(vcx, "widget-toggle-forecast");
    assert!(shown(vcx, "rp-widget-root"));

    // Partial streaming preview renders recovered KPIs instead of an error card.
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
}
