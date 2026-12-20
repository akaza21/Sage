//! Fail-closed validator for [`crate::widget_spec::WidgetSpec`].

use std::collections::HashSet;

use super::types::{
    ChartSeries, ChecklistItem, MAX_ACTION_LABEL_CHARS, MAX_ACTION_PROMPT_CHARS,
    MAX_BODY_TEXT_CHARS, MAX_CHART_HEIGHT_PX, MAX_CHART_POINTS, MAX_CHART_SERIES,
    MAX_CHECKLIST_ITEMS, MAX_SHORT_TEXT_CHARS, MAX_TABLE_COLS, MAX_TABLE_ROWS, MAX_TABS,
    MAX_WIDGET_DEPTH, MAX_WIDGET_JSON_BYTES, MAX_WIDGET_NODES, MIN_CHART_HEIGHT_PX, WidgetNode,
    WidgetSpec, WidgetSpecError, WidgetTab,
};

/// Parses and validates a widget artifact JSON payload under all structural, numeric,
/// length, and security caps.
pub fn parse_and_validate_widget(raw: &str) -> Result<WidgetSpec, WidgetSpecError> {
    if raw.len() > MAX_WIDGET_JSON_BYTES {
        return Err(WidgetSpecError::PayloadTooLarge {
            actual: raw.len(),
            limit: MAX_WIDGET_JSON_BYTES,
        });
    }
    if raw.contains('\0') {
        return Err(WidgetSpecError::UnsafeContent {
            field: "payload",
            reason: "NUL byte is not permitted",
        });
    }
    let spec: WidgetSpec =
        serde_json::from_str(raw).map_err(|e| WidgetSpecError::InvalidJson(e.to_string()))?;
    validate_opt_text("title", spec.title.as_deref(), MAX_SHORT_TEXT_CHARS)?;
    validate_opt_text("subtitle", spec.subtitle.as_deref(), MAX_SHORT_TEXT_CHARS)?;
    let mut nodes = 0usize;
    validate_node(&spec.root, 1, &mut nodes)?;
    Ok(spec)
}

fn validate_node(
    node: &WidgetNode,
    depth: usize,
    nodes: &mut usize,
) -> Result<(), WidgetSpecError> {
    if depth > MAX_WIDGET_DEPTH {
        return Err(WidgetSpecError::DepthExceeded {
            limit: MAX_WIDGET_DEPTH,
        });
    }
    *nodes += 1;
    if *nodes > MAX_WIDGET_NODES {
        return Err(WidgetSpecError::NodeLimitExceeded {
            limit: MAX_WIDGET_NODES,
        });
    }
    match node {
        WidgetNode::Stack { gap, children, .. } => {
            validate_gap(*gap)?;
            validate_children(children, depth + 1, nodes)
        }
        WidgetNode::Grid {
            columns,
            gap,
            children,
        } => {
            if !(1..=4).contains(columns) {
                return Err(bounds("grid.columns", "must be between 1 and 4"));
            }
            validate_gap(*gap)?;
            validate_children(children, depth + 1, nodes)
        }
        WidgetNode::Card {
            title,
            subtitle,
            children,
        } => {
            validate_opt_text("card.title", title.as_deref(), MAX_SHORT_TEXT_CHARS)?;
            validate_opt_text("card.subtitle", subtitle.as_deref(), MAX_SHORT_TEXT_CHARS)?;
            validate_children(children, depth + 1, nodes)
        }
        WidgetNode::Tabs { tabs, default_tab } => {
            validate_tabs(tabs, *default_tab, depth + 1, nodes)
        }
        WidgetNode::Divider => Ok(()),
        WidgetNode::Kpi {
            label,
            value,
            delta,
            ..
        } => {
            validate_req_text("kpi.label", label, MAX_SHORT_TEXT_CHARS)?;
            validate_req_text("kpi.value", value, MAX_SHORT_TEXT_CHARS)?;
            validate_opt_text("kpi.delta", delta.as_deref(), MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Progress {
            label,
            value,
            detail,
            ..
        } => {
            validate_req_text("progress.label", label, MAX_SHORT_TEXT_CHARS)?;
            if !value.is_finite() || !(0.0..=1.0).contains(value) {
                return Err(bounds(
                    "progress.value",
                    "must be a finite number in 0.0..=1.0",
                ));
            }
            validate_opt_text("progress.detail", detail.as_deref(), MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Badge { label, .. } => {
            validate_req_text("badge.label", label, MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Text { content, .. } => {
            validate_text("text.content", content, MAX_BODY_TEXT_CHARS)
        }
        WidgetNode::Table {
            columns,
            rows,
            caption,
            ..
        } => validate_table(columns, rows, caption.as_deref()),
        WidgetNode::Chart {
            title,
            height,
            series,
            ..
        } => validate_chart(title.as_deref(), *height, series),
        WidgetNode::Checklist { title, items } => validate_checklist(title.as_deref(), items),
        WidgetNode::ActionButton { label, prompt, .. } => {
            validate_req_text("action_button.label", label, MAX_ACTION_LABEL_CHARS)?;
            validate_req_text("action_button.prompt", prompt, MAX_ACTION_PROMPT_CHARS)
        }
    }
}

fn validate_children(
    children: &[WidgetNode],
    child_depth: usize,
    nodes: &mut usize,
) -> Result<(), WidgetSpecError> {
    for child in children {
        validate_node(child, child_depth, nodes)?;
    }
    Ok(())
}

fn validate_tabs(
    tabs: &[WidgetTab],
    default_tab: usize,
    child_depth: usize,
    nodes: &mut usize,
) -> Result<(), WidgetSpecError> {
    if tabs.is_empty() || tabs.len() > MAX_TABS {
        return Err(bounds(
            "tabs.tabs",
            format!("must contain between 1 and {MAX_TABS} tabs"),
        ));
    }
    if default_tab >= tabs.len() {
        return Err(bounds(
            "tabs.default_tab",
            format!("index {default_tab} out of bounds for {} tabs", tabs.len()),
        ));
    }
    for tab in tabs {
        validate_opt_text("tabs.id", tab.id.as_deref(), MAX_SHORT_TEXT_CHARS)?;
        validate_req_text("tabs.label", &tab.label, MAX_SHORT_TEXT_CHARS)?;
        validate_children(&tab.children, child_depth, nodes)?;
    }
    Ok(())
}

fn validate_table(
    columns: &[String],
    rows: &[Vec<String>],
    caption: Option<&str>,
) -> Result<(), WidgetSpecError> {
    validate_opt_text("table.caption", caption, MAX_SHORT_TEXT_CHARS)?;
    if columns.is_empty() || columns.len() > MAX_TABLE_COLS {
        return Err(bounds(
            "table.columns",
            format!("must have between 1 and {MAX_TABLE_COLS} columns"),
        ));
    }
    if rows.len() > MAX_TABLE_ROWS {
        return Err(bounds(
            "table.rows",
            format!("exceeds maximum of {MAX_TABLE_ROWS} rows"),
        ));
    }
    for col in columns {
        validate_req_text("table.columns", col, MAX_SHORT_TEXT_CHARS)?;
    }
    for row in rows {
        if row.len() != columns.len() {
            return Err(bounds(
                "table.rows",
                format!(
                    "row cell count {} does not match {} columns",
                    row.len(),
                    columns.len()
                ),
            ));
        }
        for cell in row {
            validate_text("table.cell", cell, MAX_BODY_TEXT_CHARS)?;
        }
    }
    Ok(())
}

fn validate_chart(
    title: Option<&str>,
    height: Option<u16>,
    series: &[ChartSeries],
) -> Result<(), WidgetSpecError> {
    validate_opt_text("chart.title", title, MAX_SHORT_TEXT_CHARS)?;
    if let Some(h) = height
        && !(MIN_CHART_HEIGHT_PX..=MAX_CHART_HEIGHT_PX).contains(&h)
    {
        return Err(bounds(
            "chart.height",
            format!("must be between {MIN_CHART_HEIGHT_PX} and {MAX_CHART_HEIGHT_PX}"),
        ));
    }
    if series.len() > MAX_CHART_SERIES {
        return Err(bounds(
            "chart.series",
            format!("exceeds maximum of {MAX_CHART_SERIES} series"),
        ));
    }
    for s in series {
        validate_req_text("chart.series.name", &s.name, MAX_SHORT_TEXT_CHARS)?;
        if s.data.len() > MAX_CHART_POINTS {
            return Err(bounds(
                "chart.series.data",
                format!("exceeds maximum of {MAX_CHART_POINTS} data points"),
            ));
        }
        for pt in &s.data {
            validate_req_text("chart.point.label", &pt.label, MAX_SHORT_TEXT_CHARS)?;
            if !pt.value.is_finite() {
                return Err(bounds(
                    "chart.point.value",
                    "chart point value must be finite",
                ));
            }
        }
    }
    Ok(())
}

fn validate_checklist(title: Option<&str>, items: &[ChecklistItem]) -> Result<(), WidgetSpecError> {
    validate_opt_text("checklist.title", title, MAX_SHORT_TEXT_CHARS)?;
    if items.len() > MAX_CHECKLIST_ITEMS {
        return Err(bounds(
            "checklist.items",
            format!("exceeds maximum of {MAX_CHECKLIST_ITEMS} items"),
        ));
    }
    let mut ids = HashSet::with_capacity(items.len());
    for item in items {
        validate_req_text("checklist.item.id", &item.id, MAX_SHORT_TEXT_CHARS)?;
        if !ids.insert(item.id.as_str()) {
            return Err(bounds(
                "checklist.item.id",
                format!("duplicate checklist item id '{}'", item.id),
            ));
        }
        validate_req_text("checklist.item.label", &item.label, MAX_BODY_TEXT_CHARS)?;
        validate_opt_text(
            "checklist.item.note",
            item.note.as_deref(),
            MAX_BODY_TEXT_CHARS,
        )?;
    }
    Ok(())
}

fn validate_gap(gap: Option<u8>) -> Result<(), WidgetSpecError> {
    if let Some(g) = gap
        && g > 32
    {
        return Err(bounds("gap", "must be <= 32 px"));
    }
    Ok(())
}

fn validate_opt_text(
    field: &'static str,
    value: Option<&str>,
    max_chars: usize,
) -> Result<(), WidgetSpecError> {
    match value {
        Some(v) => validate_text(field, v, max_chars),
        None => Ok(()),
    }
}

fn validate_req_text(
    field: &'static str,
    value: &str,
    max_chars: usize,
) -> Result<(), WidgetSpecError> {
    if value.trim().is_empty() {
        return Err(bounds(field, "must not be empty"));
    }
    validate_text(field, value, max_chars)
}

fn validate_text(
    field: &'static str,
    value: &str,
    max_chars: usize,
) -> Result<(), WidgetSpecError> {
    if value.chars().count() > max_chars {
        return Err(bounds(field, format!("exceeds {max_chars} characters")));
    }
    check_safe_string(field, value)
}

fn check_safe_string(field: &'static str, value: &str) -> Result<(), WidgetSpecError> {
    if value.contains('\0') {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "NUL byte is not permitted",
        });
    }
    let lower: String = value
        .chars()
        .filter(|c| !c.is_ascii_control())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if contains_scheme_ref(&lower, "file:")
        || contains_scheme_ref(&lower, "smb:")
        || lower.contains("javascript:")
        || lower.contains("vbscript:")
    {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "local file/script URI scheme is not permitted",
        });
    }
    if contains_unc_path(value) || contains_unc_path(&lower) {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "Windows UNC path is not permitted",
        });
    }
    Ok(())
}

fn contains_scheme_ref(lower: &str, scheme: &str) -> bool {
    let bytes = lower.as_bytes();
    let needle = scheme.as_bytes();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'_' | b'-' | b'.'));
            if prev_ok {
                let after = lower[i + needle.len()..].trim_start();
                if after.starts_with('/') || after.starts_with('\\') {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn contains_unc_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i] == b'\\' && bytes[i + 1] == b'\\' {
            let next = bytes[i + 2];
            if next.is_ascii_alphanumeric() || matches!(next, b'?' | b'.' | b'_') {
                return true;
            }
        }
    }
    false
}

fn bounds(field: &'static str, message: impl Into<String>) -> WidgetSpecError {
    WidgetSpecError::BoundsViolation {
        field,
        message: message.into(),
    }
}
