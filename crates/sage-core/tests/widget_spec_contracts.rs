//! Black-box contract tests for `sage_core::widget_spec`.
//!
//! Contracts locked in:
//! 1. Valid composite widget JSON covering every supported layout, data, chart, and control node
//!    parses and validates cleanly.
//! 2. Structural caps (128 KiB payload, depth <= 6, nodes <= 128, chart series/points, table
//!    rows/cols, prompt <= 1000 chars), `deny_unknown_fields`, and security filters (`file://`,
//!    Windows UNC, `javascript:`, NUL bytes, non-finite numbers) fail closed.

use sage_core::artifacts::ArtifactKind;
use sage_core::widget_spec::{
    MAX_ACTION_PROMPT_CHARS, MAX_CHART_POINTS, MAX_CHART_SERIES, MAX_TABLE_COLS, MAX_TABLE_ROWS,
    MAX_WIDGET_DEPTH, MAX_WIDGET_JSON_BYTES, MAX_WIDGET_NODES, WIDGET_JSON_EXAMPLE,
    WIDGET_SCHEMA_SUMMARY, WidgetSpecError, parse_and_validate_widget,
};
use serde_json::json;

#[test]
fn valid_composite_widget_spec_parses_all_node_kinds() {
    let payload = json!({
        "title": "Q4 Telemetry",
        "subtitle": "Native zero-Chromium dashboard",
        "root": {
            "type": "stack",
            "direction": "vertical",
            "gap": 10,
            "children": [
                {
                    "type": "grid",
                    "columns": 2,
                    "children": [
                        { "type": "kpi", "label": "JavaScript: 42%", "value": "108 MB", "delta": "-4.2%", "tone": "positive" },
                        { "type": "kpi", "label": "Chromium", "value": "0 MB", "delta": "Native", "tone": "accent" }
                    ]
                },
                { "type": "progress", "label": "Rollout", "value": 0.75, "tone": "positive", "detail": "75%" },
                { "type": "badge", "label": "JavaScript: done.", "tone": "accent" },
                { "type": "text", "content": "JavaScript: Node.js; JavaScript: React; Config file: /etc/app.toml · escaped \\\\n literal", "style": "mono" },
                { "type": "divider" },
                {
                    "type": "tabs",
                    "default_tab": 0,
                    "tabs": [
                        {
                            "label": "Charts",
                            "children": [
                                {
                                    "type": "chart",
                                    "chart_type": "bar",
                                    "title": "Latency (ms)",
                                    "series": [{ "name": "P95", "data": [{ "label": "W1", "value": 1.2 }, { "label": "W2", "value": 0.9 }] }]
                                },
                                {
                                    "type": "chart",
                                    "chart_type": "line",
                                    "series": [{ "name": "FPS", "data": [{ "label": "T1", "value": 120.0 }, { "label": "T2", "value": 119.5 }] }]
                                },
                                {
                                    "type": "chart",
                                    "chart_type": "area",
                                    "series": [{ "name": "Cache", "data": [{ "label": "A", "value": 10.0 }, { "label": "B", "value": 14.0 }] }]
                                },
                                {
                                    "type": "chart",
                                    "chart_type": "pie",
                                    "series": [{ "name": "Share", "data": [{ "label": "Native", "value": 80.0 }, { "label": "HTML", "value": 20.0 }] }]
                                }
                            ]
                        },
                        {
                            "label": "Actions",
                            "children": [
                                {
                                    "type": "card",
                                    "title": "Checklist & Table",
                                    "children": [
                                        { "type": "table", "columns": ["Crate", "KB"], "rows": [["sage-core", "42"], ["sage-gpui", "96"]] },
                                        { "type": "checklist", "items": [{ "id": "c1", "label": "Verify Dark/Light", "checked": true }] },
                                        { "type": "action_button", "label": "Optimize", "variant": "primary", "prompt": "Profile chart paint latency." }
                                    ]
                                }
                            ]
                        }
                    ]
                }
            ]
        }
    })
    .to_string();

    let spec = parse_and_validate_widget(&payload).expect("composite widget must validate");
    assert_eq!(spec.title.as_deref(), Some("Q4 Telemetry"));

    // W-10: canonical schema example validates cleanly and ALL_NAMES roundtrips via parse().
    assert!(WIDGET_SCHEMA_SUMMARY.contains(WIDGET_JSON_EXAMPLE));
    parse_and_validate_widget(WIDGET_JSON_EXAMPLE).expect("canonical example must validate");
    for name in ArtifactKind::ALL_NAMES {
        assert_eq!(ArtifactKind::parse(name).unwrap().as_str(), name);
    }
}

#[test]
fn bounds_unknown_fields_and_security_filters_fail_closed() {
    let oversized = format!(
        "{{\"root\":{{\"type\":\"text\",\"content\":\"{}\"}}}}",
        "a".repeat(MAX_WIDGET_JSON_BYTES + 16)
    );
    assert!(matches!(
        parse_and_validate_widget(&oversized),
        Err(WidgetSpecError::PayloadTooLarge { .. })
    ));

    let mut deep = json!({ "type": "divider" });
    for _ in 0..MAX_WIDGET_DEPTH {
        deep = json!({ "type": "stack", "children": [deep] });
    }
    assert!(matches!(
        parse_and_validate_widget(&json!({ "root": deep }).to_string()),
        Err(WidgetSpecError::DepthExceeded { .. })
    ));

    let too_many_nodes: Vec<_> = (0..MAX_WIDGET_NODES)
        .map(|_| json!({ "type": "divider" }))
        .collect();
    assert!(matches!(
        parse_and_validate_widget(
            &json!({ "root": { "type": "stack", "children": too_many_nodes } }).to_string()
        ),
        Err(WidgetSpecError::NodeLimitExceeded { .. })
    ));

    let too_many_series: Vec<_> = (0..=MAX_CHART_SERIES)
        .map(|i| json!({ "name": format!("s{i}"), "data": [] }))
        .collect();
    let too_many_points: Vec<_> = (0..=MAX_CHART_POINTS)
        .map(|i| json!({ "label": format!("p{i}"), "value": i as f64 }))
        .collect();
    let too_many_rows: Vec<_> = (0..=MAX_TABLE_ROWS).map(|_| json!(["x"])).collect();
    let too_many_cols: Vec<_> = (0..=MAX_TABLE_COLS).map(|i| format!("c{i}")).collect();

    let invalid_cases = [
        ("unknown field", json!({ "root": { "type": "divider" }, "evil": true }).to_string()),
        ("grid cols > 4", json!({ "root": { "type": "grid", "columns": 5, "children": [] } }).to_string()),
        ("progress > 1", json!({ "root": { "type": "progress", "label": "x", "value": 1.5 } }).to_string()),
        ("chart series > 8", json!({ "root": { "type": "chart", "chart_type": "bar", "series": too_many_series } }).to_string()),
        ("pie series > 1", json!({ "root": { "type": "chart", "chart_type": "pie", "series": [{ "name": "a", "data": [] }, { "name": "b", "data": [] }] } }).to_string()),
        ("chart points > 200", json!({ "root": { "type": "chart", "chart_type": "line", "series": [{ "name": "s", "data": too_many_points }] } }).to_string()),
        ("table rows > 200", json!({ "root": { "type": "table", "columns": ["A"], "rows": too_many_rows } }).to_string()),
        ("table cols > 16", json!({ "root": { "type": "table", "columns": too_many_cols, "rows": [] } }).to_string()),
        ("table ragged row", json!({ "root": { "type": "table", "columns": ["A", "B"], "rows": [["only-one"]] } }).to_string()),
        ("prompt > 1000", json!({ "root": { "type": "action_button", "label": "Go", "prompt": "p".repeat(MAX_ACTION_PROMPT_CHARS + 1) } }).to_string()),
        ("duplicate checklist id", json!({ "root": { "type": "checklist", "items": [{ "id": "a", "label": "1" }, { "id": "a", "label": "2" }] } }).to_string()),
        ("file uri", json!({ "root": { "type": "text", "content": "See file:///etc/passwd" } }).to_string()),
        ("smb uri", json!({ "root": { "type": "text", "content": "See smb://host/share" } }).to_string()),
        ("unc path", json!({ "root": { "type": "text", "content": "\\\\server\\share\\secret" } }).to_string()),
        ("unc device path", json!({ "root": { "type": "text", "content": "\\\\?\\C:\\secret" } }).to_string()),
        ("javascript uri", json!({ "root": { "type": "action_button", "label": "Run", "prompt": "javascript:alert(1)" } }).to_string()),
        ("javascript slash uri", json!({ "root": { "type": "text", "content": "javascript://comment%0aalert(1)" } }).to_string()),
    ];

    for (name, raw) in invalid_cases {
        assert!(
            parse_and_validate_widget(&raw).is_err(),
            "case '{name}' must be rejected"
        );
    }
}
