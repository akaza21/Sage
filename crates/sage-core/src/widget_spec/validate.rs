//! Fail-closed validator for [`crate::widget_spec::WidgetSpec`].

use std::collections::HashSet;

use super::security::{bounds, validate_opt_text, validate_req_text, validate_text};
use super::types::{
    ChecklistItem, MAX_ACTION_LABEL_CHARS, MAX_ACTION_PROMPT_CHARS, MAX_BODY_TEXT_CHARS,
    MAX_CHECKLIST_ITEMS, MAX_SHORT_TEXT_CHARS, MAX_TABLE_COLS, MAX_TABLE_FILTERS, MAX_TABLE_ROWS,
    MAX_TABS, MAX_WIDGET_DEPTH, MAX_WIDGET_JSON_BYTES, MAX_WIDGET_NODES, TableFilterBinding,
    WidgetNode, WidgetSpec, WidgetSpecError, WidgetTab,
};
use super::validate_ext::{
    validate_bind_key, validate_chart, validate_kpi, validate_select, validate_slider,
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
    validate_widget_spec(&spec)?;
    Ok(spec)
}

/// Validates an already-deserialized [`WidgetSpec`] under all structural and security caps.
pub fn validate_widget_spec(spec: &WidgetSpec) -> Result<(), WidgetSpecError> {
    validate_opt_text("title", spec.title.as_deref(), MAX_SHORT_TEXT_CHARS)?;
    validate_opt_text("subtitle", spec.subtitle.as_deref(), MAX_SHORT_TEXT_CHARS)?;
    let mut nodes = 0usize;
    validate_node(&spec.root, 1, &mut nodes)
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
            compute,
            ..
        } => validate_kpi(label, value, delta.as_deref(), compute.as_ref()),
        WidgetNode::Progress {
            label,
            value,
            detail,
            ..
        } => {
            validate_req_text("progress.label", label, MAX_SHORT_TEXT_CHARS)?;
            if !value.is_finite() || !(0.0..=1.0).contains(value) {
                return Err(bounds("progress.value", "must be finite in 0.0..=1.0"));
            }
            validate_opt_text("progress.detail", detail.as_deref(), MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Badge { label, .. } => {
            validate_req_text("badge.label", label, MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Text { content, .. } => {
            validate_text("text.content", content, MAX_BODY_TEXT_CHARS)
        }
        WidgetNode::Select {
            bind_key,
            label,
            options,
            default,
        } => validate_select(bind_key, label.as_deref(), options, default.as_deref()),
        WidgetNode::Slider {
            bind_key,
            label,
            min,
            max,
            step,
            default,
            unit,
        } => validate_slider(
            bind_key,
            label,
            *min,
            *max,
            *step,
            *default,
            unit.as_deref(),
        ),
        WidgetNode::Toggle {
            bind_key, label, ..
        } => {
            validate_bind_key("toggle.bind_key", bind_key)?;
            validate_req_text("toggle.label", label, MAX_SHORT_TEXT_CHARS)
        }
        WidgetNode::Search {
            bind_key,
            placeholder,
        } => {
            validate_bind_key("search.bind_key", bind_key)?;
            validate_opt_text(
                "search.placeholder",
                placeholder.as_deref(),
                MAX_SHORT_TEXT_CHARS,
            )
        }
        WidgetNode::Table {
            columns,
            rows,
            caption,
            filter_by,
            search_key,
            ..
        } => validate_table(
            columns,
            rows,
            caption.as_deref(),
            filter_by,
            search_key.as_deref(),
        ),
        WidgetNode::Chart {
            chart_type,
            inner_radius,
            center_label,
            title,
            height,
            series,
            filter_key,
            toggle_series_key,
            scale_key,
            min_value_key,
            ..
        } => {
            validate_opt_text(
                "chart.center_label",
                center_label.as_deref(),
                MAX_SHORT_TEXT_CHARS,
            )?;
            for key in [filter_key, toggle_series_key, scale_key, min_value_key]
                .into_iter()
                .flatten()
            {
                validate_bind_key("chart.bind_key", key)?;
            }
            validate_chart(
                *chart_type,
                *inner_radius,
                title.as_deref(),
                *height,
                series,
            )
        }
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
            format!("must contain 1..={MAX_TABS} tabs"),
        ));
    }
    if default_tab >= tabs.len() {
        return Err(bounds("tabs.default_tab", "index out of bounds"));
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
    filter_by: &[TableFilterBinding],
    search_key: Option<&str>,
) -> Result<(), WidgetSpecError> {
    validate_opt_text("table.caption", caption, MAX_SHORT_TEXT_CHARS)?;
    if columns.is_empty() || columns.len() > MAX_TABLE_COLS {
        return Err(bounds(
            "table.columns",
            format!("must have 1..={MAX_TABLE_COLS} columns"),
        ));
    }
    if rows.len() > MAX_TABLE_ROWS {
        return Err(bounds(
            "table.rows",
            format!("exceeds maximum of {MAX_TABLE_ROWS} rows"),
        ));
    }
    if filter_by.len() > MAX_TABLE_FILTERS {
        return Err(bounds(
            "table.filter_by",
            format!("exceeds {MAX_TABLE_FILTERS} filters"),
        ));
    }
    for col in columns {
        validate_req_text("table.columns", col, MAX_SHORT_TEXT_CHARS)?;
    }
    for f in filter_by {
        validate_req_text("table.filter_by.column", &f.column, MAX_SHORT_TEXT_CHARS)?;
        validate_bind_key("table.filter_by.bind_key", &f.bind_key)?;
    }
    if let Some(key) = search_key {
        validate_bind_key("table.search_key", key)?;
    }
    for row in rows {
        if row.len() != columns.len() {
            return Err(bounds(
                "table.rows",
                "row cell count does not match columns",
            ));
        }
        for cell in row {
            validate_text("table.cell", cell, MAX_BODY_TEXT_CHARS)?;
        }
    }
    Ok(())
}

fn validate_checklist(title: Option<&str>, items: &[ChecklistItem]) -> Result<(), WidgetSpecError> {
    validate_opt_text("checklist.title", title, MAX_SHORT_TEXT_CHARS)?;
    if items.len() > MAX_CHECKLIST_ITEMS {
        return Err(bounds(
            "checklist.items",
            format!("exceeds {MAX_CHECKLIST_ITEMS} items"),
        ));
    }
    let mut ids = HashSet::with_capacity(items.len());
    for item in items {
        validate_req_text("checklist.item.id", &item.id, MAX_SHORT_TEXT_CHARS)?;
        if !ids.insert(item.id.as_str()) {
            return Err(bounds(
                "checklist.item.id",
                format!("duplicate id '{}'", item.id),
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
    if gap.is_some_and(|g| g > 32) {
        return Err(bounds("gap", "must be <= 32 px"));
    }
    Ok(())
}
