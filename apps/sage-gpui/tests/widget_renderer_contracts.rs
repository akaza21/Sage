use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use gpui_component::Root;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::SagePalette;
use sage_gpui::widgets::render_widget_artifact;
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
