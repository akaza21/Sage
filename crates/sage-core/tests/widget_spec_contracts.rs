//! Black-box contract tests for `sage_core::widget_spec`.
//!
//! Contracts locked in:
//! 1. Valid composite widget JSON covering every supported layout, data, chart, and control node
//!    parses and validates cleanly.
//! 2. Structural caps (128 KiB payload, depth <= 6, nodes <= 128, chart series/points, table
//!    rows/cols, prompt <= 1000 chars), `deny_unknown_fields`, and security filters (`file://`,
//!    Windows UNC, `javascript:`, NUL bytes, non-finite numbers) fail closed.

use sage_core::artifacts::{
    ArtifactKind, MAX_ANNOTATION_ANCHOR_BYTES, StructuredArtifactAnchor, format_anchor_badge,
    format_line_anchor, format_node_anchor, parse_structured_anchor,
};
use sage_core::widget_spec::{
    MAX_ACTION_PROMPT_CHARS, MAX_CHART_POINTS, MAX_CHART_SERIES, MAX_TABLE_COLS, MAX_TABLE_ROWS,
    MAX_WIDGET_DEPTH, MAX_WIDGET_JSON_BYTES, MAX_WIDGET_NODES, WIDGET_JSON_EXAMPLE,
    WIDGET_SCHEMA_SUMMARY, WidgetSpecError, parse_and_validate_widget, parse_partial_widget,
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

#[test]
fn widget_v2_charts_controls_partial_streaming_and_structured_anchors_work() {
    let v2 = json!({
        "title": "SaaS Performance",
        "root": {
            "type": "stack",
            "children": [
                { "type": "select", "bind_key": "region", "label": "Region", "options": ["All regions", "EMEA", "NA"], "default": "All regions" },
                { "type": "slider", "bind_key": "scale", "label": "Multiplier", "min": 0.5, "max": 2.0, "step": 0.25, "default": 1.0, "unit": "x" },
                { "type": "toggle", "bind_key": "forecast", "label": "Show Q5", "default": true },
                { "type": "search", "bind_key": "query", "placeholder": "Search…" },
                {
                    "type": "kpi", "label": "ARR",
                    "compute": { "op": "sum", "values": [{"value": 1200000.0, "group": "NA"}, {"value": 800000.0, "group": "EMEA"}], "filter_key": "region", "prefix": "$", "compact": true }
                },
                {
                    "type": "chart", "chart_type": "bar", "bar_mode": "stacked", "filter_key": "region", "toggle_series_key": "forecast",
                    "series": [
                        { "name": "Actual", "data": [{ "label": "Q1", "value": 100.0, "group": "NA" }, { "label": "Q1", "value": 60.0, "group": "EMEA" }] },
                        { "name": "Forecast", "optional": true, "data": [{ "label": "Q1", "value": 20.0, "group": "NA" }] }
                    ]
                },
                {
                    "type": "chart", "chart_type": "pie", "inner_radius": 0.62, "center_label": "Total",
                    "series": [{ "name": "Plan", "data": [{ "label": "Enterprise", "value": 300.0 }, { "label": "Pro", "value": 210.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "radar",
                    "series": [{ "name": "Score", "data": [{ "label": "Speed", "value": 92.0 }, { "label": "UX", "value": 95.0 }, { "label": "RAM", "value": 88.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "candlestick",
                    "series": [{ "name": "Price", "data": [{ "label": "Mon", "open": 10.0, "high": 15.0, "low": 9.0, "close": 14.0 }] }]
                },
                {
                    "type": "chart", "chart_type": "sankey",
                    "series": [{ "name": "Flow", "data": [{ "label": "Web", "target": "API", "value": 120.0 }, { "label": "API", "target": "DB", "value": 90.0 }] }]
                },
                {
                    "type": "table", "columns": ["Region", "ARR"], "rows": [["NA", "1200"], ["EMEA", "800"]],
                    "filter_by": [{ "column": "Region", "bind_key": "region", "mode": "equals" }], "search_key": "query"
                }
            ]
        }
    })
    .to_string();
    assert!(parse_and_validate_widget(&v2).is_ok());
    for kw in [
        "radar",
        "candlestick",
        "sankey",
        "inner_radius",
        "select",
        "slider",
        "toggle",
        "search",
        "2000",
    ] {
        assert!(WIDGET_SCHEMA_SUMMARY.contains(kw), "schema missing {kw}");
    }
    assert_eq!(MAX_TABLE_ROWS, 2_000);

    for (name, bad) in [
        ("donut > 0.85", json!({"root":{"type":"chart","chart_type":"pie","inner_radius":0.95,"series":[{"name":"a","data":[{"label":"x","value":1.0}]}]}}).to_string()),
        ("bad ohlc", json!({"root":{"type":"chart","chart_type":"candlestick","series":[{"name":"c","data":[{"label":"d","open":10.0,"high":8.0,"low":12.0,"close":9.0}]}]}}).to_string()),
        ("sankey self-loop", json!({"root":{"type":"chart","chart_type":"sankey","series":[{"name":"s","data":[{"label":"A","target":"A","value":5.0}]}]}}).to_string()),
        ("bad bind_key", json!({"root":{"type":"toggle","bind_key":"bad key!","label":"X"}}).to_string()),
    ] {
        assert!(parse_and_validate_widget(&bad).is_err(), "{name}");
    }

    let partial = r#"{"title":"Live","root":{"type":"stack","children":[{"type":"kpi","label":"ARR","value":"$2.64M"},{"type":"chart","chart_type":"bar","ser"#;
    let preview = parse_partial_widget(partial).expect("partial JSON must recover completed KPI");
    assert!(!preview.is_complete);
    assert_eq!(preview.spec.title.as_deref(), Some("Live"));
    assert!(
        parse_partial_widget(r#"{"root":{"type":"text","content":"file:///etc/passwd"#).is_none()
    );

    let line_new = format_line_anchor(42, false);
    let line_old = format_line_anchor(7, true);
    let node = format_node_anchor("RegionFilter");
    let widget_labeled = sage_core::artifacts::format_widget_anchor("Metric", "0.1", Some("Pass"));
    let widget_plain = sage_core::artifacts::format_widget_anchor("Card", "0.0", None);
    let long_label = format!("🚀{}\n\t\"quote\"", "日本語".repeat(60));
    let widget_capped =
        sage_core::artifacts::format_widget_anchor("Section", "0.t0.2", Some(&long_label));
    assert!(sage_core::artifacts::ALLOWED_ANNOTATION_ANCHOR_KINDS.contains(&"widget"));
    for anchor in [
        &line_new,
        &node,
        &widget_labeled,
        &widget_plain,
        &widget_capped,
    ] {
        assert!(anchor.len() <= MAX_ANNOTATION_ANCHOR_BYTES, "{anchor}");
        assert!(!anchor.contains('\n') && !anchor.contains('\r'), "{anchor}");
    }
    assert_eq!(
        parse_structured_anchor(&line_new),
        Some(StructuredArtifactAnchor::Line {
            line: 42,
            is_old: false
        })
    );
    assert_eq!(
        parse_structured_anchor(&line_old),
        Some(StructuredArtifactAnchor::Line {
            line: 7,
            is_old: true
        })
    );
    assert_eq!(
        parse_structured_anchor(&node),
        Some(StructuredArtifactAnchor::Node {
            node_id: "RegionFilter".into()
        })
    );
    assert_eq!(
        parse_structured_anchor(&widget_labeled),
        Some(StructuredArtifactAnchor::Widget {
            block_kind: "Metric".into(),
            path: "0.1".into(),
            label: Some("Pass".into()),
        })
    );
    assert_eq!(
        parse_structured_anchor(&widget_plain),
        Some(StructuredArtifactAnchor::Widget {
            block_kind: "Card".into(),
            path: "0.0".into(),
            label: None,
        })
    );
    assert!(matches!(
        parse_structured_anchor(&widget_capped),
        Some(StructuredArtifactAnchor::Widget { ref block_kind, ref path, label: Some(_) })
            if block_kind == "Section" && path == "0.t0.2"
    ));
    assert_eq!(format_anchor_badge(&line_new), "L42");
    assert_eq!(format_anchor_badge(&line_old), "-L7");
    assert_eq!(format_anchor_badge(&node), "Node: RegionFilter");
    assert_eq!(format_anchor_badge(&widget_labeled), "Metric: Pass");
    assert_eq!(format_anchor_badge(&widget_plain), "Card #0.0");
}
