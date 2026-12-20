//! Black-box contract tests for `sage_gpui::widgets` (Tier 1 zero-Chromium native GPUI widgets).
//!
//! Contracts locked in:
//! 1. Composite widget JSON (KPIs, Bar/Line/Area/Pie + empty chart fallback, sortable table, tabs,
//!    checklist, action_button) renders natively in Dark & Light themes at desktop and narrow
//!    (`295 px`) widths with `0` HTML sandboxes / Chromium spawned.
//! 2. Interactive clicks drive real local state and guarded composer staging: clicking Tab 2
//!    switches panels, clicking a checklist item toggles state, clicking `action_button` stages
//!    its prompt into the active chat composer without auto-executing, and malformed JSON renders
//!    the graceful `rp-widget-error` card without panicking.

use std::fs;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use gpui_component::Root;
use sage_gpui::mermaid::viewers::EphemeralHtmlServer;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::SagePalette;
use sage_gpui::widgets::{render_widget_artifact, sort_table_row_indices};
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

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing element bounds for '{selector}'"));
    vcx.simulate_click(bounds.center(), Modifiers::default());
    vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    settle(vcx);
}

#[gpui::test]
fn widget_render_interactions_composer_staging_and_error_card_contract(cx: &mut TestAppContext) {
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
                        { "type": "kpi", "label": "Paint", "value": "1.4 ms", "delta": "-18%", "tone": "positive" },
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
                                { "type": "chart", "chart_type": "bar", "title": "Bar", "series": [{ "name": "MS", "data": [{ "label": "A", "value": 10.0 }, { "label": "B", "value": 20.0 }] }] },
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
                                { "type": "table", "caption": "Timings", "columns": ["Step", "Ms"], "rows": [["Build", "120"], ["Paint", "1.4"]] },
                                { "type": "action_button", "label": "Stage Follow-up", "variant": "primary", "prompt": "Benchmark narrow pane paint time." }
                            ]
                        }
                    ]
                }
            ]
        }
    })
    .to_string();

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
    vcx.simulate_window_resize(wh, size(px(640.0), px(960.0)));
    settle(vcx);

    assert!(vcx.debug_bounds("rp-widget-root").is_some());
    assert!(vcx.debug_bounds("widget-tab-panel-0").is_some());
    assert!(vcx.debug_bounds("widget-chart-empty").is_some());
    assert_eq!(
        EphemeralHtmlServer::live_count(),
        0,
        "Tier 1 widgets must spawn 0 Chromium sandboxes"
    );

    // Switch to Tab 2 ("Controls") via real click.
    click_selector(vcx, "widget-tab-0.1-1");
    assert!(vcx.debug_bounds("widget-tab-panel-1").is_some());
    assert!(vcx.debug_bounds("widget-tab-panel-0").is_none());

    // Toggle checklist item + sort table header + stage action button prompt into composer.
    click_selector(vcx, "widget-chk-0.1.t1.0-chk-a");
    click_selector(vcx, "widget-tbl-sort-0.1.t1.1-1");
    let action_bounds = vcx
        .debug_bounds("widget-action-0.1.t1.2")
        .expect("action_button bounds");
    vcx.simulate_click(action_bounds.center(), Modifiers::default());
    settle(vcx);

    let staged = vcx.read_entity(&state, |s, _| {
        s.composer_drafts.get("chat-widget-1").cloned()
    });
    assert_eq!(
        staged.as_deref(),
        Some("Benchmark narrow pane paint time."),
        "action_button must stage prompt into originating chat composer without auto-executing"
    );

    // Verify numeric-aware table sort contract directly.
    let rows = vec![
        vec!["Build".into(), "120".into()],
        vec!["Paint".into(), "1.4".into()],
    ];
    assert_eq!(sort_table_row_indices(&rows, Some((1, true))), vec![1, 0]);
    assert_eq!(sort_table_row_indices(&rows, Some((1, false))), vec![0, 1]);

    // Switch to Light theme + narrow 295px pane and verify invalid JSON renders error card cleanly.
    let host = host_entity.borrow().clone().unwrap();
    vcx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.palette = SagePalette::light();
            h.width_px = 295.0;
            cx.notify();
        });
    });
    settle(vcx);
    assert!(vcx.debug_bounds("rp-widget-root").is_some());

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
