//! Black-box contract tests for `sage_gpui::widgets` (Tier 1 zero-Chromium native GPUI widgets).
//!
//! Contracts locked in:
//! 1. Composite widget JSON (KPIs, multi-series Bar/Line/Area/Pie + empty chart fallback, sortable
//!    3-row table, tabs, checklist, action_button) renders natively in Dark desktop and Light
//!    narrow (`295 px`) panes with every chart bounded inside the host and `0` Chromium sandboxes.
//! 2. Single-click interactions drive real observable state transitions (tabs switch panels,
//!    checklist toggles `0/1 -> 1/1 -> 0/1`, 3-row table reorders ascending vs descending vs
//!    unsorted distinctly, `action_button` stages composer prompt without auto-executing),
//!    malformed JSON renders `rp-widget-error`, and `Code` with `lang="widget"` stays `Documents`.

use std::fs;
use std::time::Instant;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
    size,
};
use gpui_component::Root;
use sage_gpui::agent::artifact_surface::{ArtifactGroup, artifact_group_for_kind};
use sage_gpui::mermaid::viewers::EphemeralHtmlServer;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::SagePalette;
use sage_gpui::widgets::render_widget_artifact;
use serde_json::json;

struct WidgetHost {
    artifact_id: String,
    json: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
    width_px: f32,
}

impl Render for WidgetHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "widget-test-host".into())
            .w(px(self.width_px))
            .h_full()
            .p(px(10.0))
            .child(render_widget_artifact(
                &self.artifact_id,
                &self.json,
                self.state.clone(),
                &self.palette,
            ))
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn click_once(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing element bounds for '{selector}'"));
    vcx.simulate_click(bounds.center(), Modifiers::default());
    settle(vcx);
}

#[gpui::test]
fn widget_render_interactions_light_narrow_and_error_card_contract(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-widget-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&base).unwrap();
    let rt = BackendRuntime::open_in(base.clone()).unwrap();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.active_chat_id = Some("chat-widget-1".into());
        s
    });

    let valid_json = json!({
        "title": "Latency Overview",
        "subtitle": "Zero-Chromium native GPUI",
        "root": {
            "type": "stack",
            "direction": "vertical",
            "children": [
                {
                    "type": "grid",
                    "columns": 2,
                    "children": [
                        { "type": "kpi", "label": "JavaScript: Node.js", "value": "1.4 ms", "delta": "-18%", "tone": "positive" },
                        { "type": "progress", "label": "Coverage", "value": 0.85, "tone": "accent" }
                    ]
                },
                {
                    "type": "tabs",
                    "default_tab": 0,
                    "tabs": [
                        {
                            "label": "Charts",
                            "children": [
                                { "type": "chart", "chart_type": "bar", "title": "Multi-Series Bar", "series": [
                                    { "name": "Desktop", "data": [{ "label": "A", "value": 10.0 }, { "label": "B", "value": 20.0 }] },
                                    { "name": "Mobile", "data": [{ "label": "A", "value": 6.0 }, { "label": "B", "value": 14.0 }] }
                                ]},
                                { "type": "chart", "chart_type": "line", "series": [{ "name": "Trend", "data": [{ "label": "T1", "value": 5.0 }, { "label": "T2", "value": 8.0 }] }] },
                                { "type": "chart", "chart_type": "area", "series": [
                                    { "name": "S1", "data": [{ "label": "X", "value": 3.0 }, { "label": "Y", "value": 6.0 }] },
                                    { "name": "S2", "data": [{ "label": "X", "value": 2.0 }, { "label": "Y", "value": 4.0 }] }
                                ]},
                                { "type": "chart", "chart_type": "pie", "series": [{ "name": "Mix", "data": [{ "label": "Native", "value": 75.0 }, { "label": "HTML", "value": 25.0 }] }] },
                                { "type": "chart", "chart_type": "bar", "title": "Empty", "series": [] }
                            ]
                        },
                        {
                            "label": "Controls",
                            "children": [
                                { "type": "checklist", "title": "Release Checks", "items": [{ "id": "chk-a", "label": "Inspect screenshots", "checked": false }] },
                                { "type": "table", "caption": "Timings", "columns": ["Step", "Ms"], "rows": [["Mid", "40"], ["Slow", "120"], ["Fast", "1.4"]] },
                                { "type": "action_button", "label": "Stage Follow-up", "variant": "primary", "prompt": "Benchmark narrow pane paint time." }
                            ]
                        }
                    ]
                }
            ]
        }
    })
    .to_string();

    assert_eq!(
        artifact_group_for_kind("Code", "widget"),
        ArtifactGroup::Documents
    );
    assert_eq!(
        artifact_group_for_kind("Widget", "widget"),
        ArtifactGroup::Data
    );

    let host_entity: std::rc::Rc<std::cell::RefCell<Option<Entity<WidgetHost>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let host_slot = host_entity.clone();
    let st_win = state.clone();
    let (_, vcx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|_| WidgetHost {
            artifact_id: "w-1".into(),
            json: valid_json.clone(),
            state: st_win,
            palette: SagePalette::dark(),
            width_px: 520.0,
        });
        *host_slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, size(px(640.0), px(1400.0)));
    settle(vcx);

    assert!(vcx.debug_bounds("rp-widget-root").is_some());
    assert!(vcx.debug_bounds("widget-tab-panel-0").is_some());
    assert!(vcx.debug_bounds("widget-chart-empty").is_some());
    assert_eq!(EphemeralHtmlServer::live_count(), 0);

    // Single click on Tab 2 switches panels; single clicks toggle checklist & 3-row table sort.
    click_once(vcx, "widget-tab-0.1-1");
    assert!(vcx.debug_bounds("widget-tab-panel-1").is_some());
    assert!(vcx.debug_bounds("widget-tab-panel-0").is_none());

    assert!(vcx.debug_bounds("widget-chk-count-0-of-1").is_some());
    click_once(vcx, "widget-chk-0.1.t1.0-chk-a");
    assert!(vcx.debug_bounds("widget-chk-count-1-of-1").is_some());
    click_once(vcx, "widget-chk-0.1.t1.0-chk-a");
    assert!(vcx.debug_bounds("widget-chk-count-0-of-1").is_some());

    // 3-row table: unsorted [0:40, 1:120, 2:1.4] -> asc [2, 0, 1] -> desc [1, 0, 2].
    assert!(vcx.debug_bounds("widget-tbl-0.1.t1.1-r0-src-0").is_some());
    click_once(vcx, "widget-tbl-sort-0.1.t1.1-1");
    assert!(vcx.debug_bounds("widget-tbl-0.1.t1.1-r0-src-2").is_some());
    assert!(vcx.debug_bounds("widget-tbl-0.1.t1.1-r2-src-1").is_some());
    click_once(vcx, "widget-tbl-sort-0.1.t1.1-1");
    assert!(vcx.debug_bounds("widget-tbl-0.1.t1.1-r0-src-1").is_some());
    assert!(vcx.debug_bounds("widget-tbl-0.1.t1.1-r2-src-2").is_some());

    click_once(vcx, "widget-action-0.1.t1.2");
    let staged = vcx.read_entity(&state, |s, _| {
        s.composer_drafts.get("chat-widget-1").cloned()
    });
    assert_eq!(staged.as_deref(), Some("Benchmark narrow pane paint time."));

    // W-12: Render the composite widget + all 4 charts in Light theme at 295 px width and verify
    // every chart card and root stays inside the 295 px host with zero horizontal overflow.
    click_once(vcx, "widget-tab-0.1-0");
    let host = host_entity.borrow().clone().unwrap();
    vcx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.palette = SagePalette::light();
            h.width_px = 295.0;
            cx.notify();
        });
    });
    settle(vcx);
    let host_bounds = vcx.debug_bounds("widget-test-host").expect("295px host");
    let host_right = f32::from(host_bounds.right());
    for sel in [
        "rp-widget-root",
        "widget-chart-w-1-0.1.t0.0",
        "widget-chart-w-1-0.1.t0.1",
        "widget-chart-w-1-0.1.t0.2",
        "widget-chart-w-1-0.1.t0.3",
        "widget-chart-empty",
    ] {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("missing Light/295px selector '{sel}'"));
        assert!(
            f32::from(b.right()) <= host_right + 1.0,
            "selector '{sel}' overflowed 295px host: {b:?} vs {host_bounds:?}"
        );
    }

    // Measure warm repaint of a ~110 KiB worst-case table payload (keyed parse cache hit).
    let big_rows: Vec<_> = (0..180)
        .map(|i| vec![format!("Row {i:03}"), "x".repeat(600)])
        .collect();
    let big_json = json!({
        "title": "Large Table Benchmark",
        "root": { "type": "table", "columns": ["ID", "Payload"], "rows": big_rows }
    })
    .to_string();
    assert!(big_json.len() > 100_000 && big_json.len() <= 131_072);
    vcx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.json = big_json.clone();
            cx.notify();
        });
    });
    settle(vcx);
    assert!(vcx.debug_bounds("rp-widget-root").is_some());
    let t0 = Instant::now();
    for _ in 0..10 {
        vcx.update(|w, cx| {
            host.update(cx, |_, cx| cx.notify());
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    }
    let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 10.0;
    eprintln!(
        "WIDGET_118KIB_WARM_FRAME_MS={avg_ms:.2} (payload_bytes={})",
        big_json.len()
    );

    vcx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.json = "{ not valid json".into();
            cx.notify();
        });
    });
    settle(vcx);
    assert!(vcx.debug_bounds("rp-widget-error").is_some());
    assert_eq!(EphemeralHtmlServer::live_count(), 0);
    let _ = fs::remove_dir_all(&base);
}
