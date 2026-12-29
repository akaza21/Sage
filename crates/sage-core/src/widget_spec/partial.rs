//! Tolerant partial-JSON prefix recovery for streaming Tier 1 widget artifacts.
//!
//! Recovers already-completed KPI, card, table, control, and chart nodes while an agent is
//! still streaming a `kind: "widget"` payload, while keeping the full security/bounds validator
//! enforced on every recovered node.

use serde_json::{Map, Value};

use super::types::{MAX_WIDGET_JSON_BYTES, WidgetNode, WidgetSpec};
use super::validate::{parse_and_validate_widget, validate_widget_spec};

#[derive(Debug, Clone, PartialEq)]
pub struct PartialWidgetPreview {
    pub spec: WidgetSpec,
    pub is_complete: bool,
}

/// Attempts to parse a possibly incomplete streaming widget JSON prefix into a validated
/// [`PartialWidgetPreview`]. Returns `None` if unsafe or too early to yield any valid node.
pub fn parse_partial_widget(raw: &str) -> Option<PartialWidgetPreview> {
    if raw.len() > MAX_WIDGET_JSON_BYTES || raw.contains('\0') {
        return None;
    }
    if let Ok(spec) = parse_and_validate_widget(raw) {
        return Some(PartialWidgetPreview {
            spec,
            is_complete: true,
        });
    }
    let repaired = close_truncated_json(raw)?;
    let mut value: Value = serde_json::from_str(&repaired).ok()?;
    let obj = value.as_object_mut()?;
    let title = obj.get("title").and_then(Value::as_str).map(str::to_owned);
    let subtitle = obj
        .get("subtitle")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let root = obj
        .get_mut("root")
        .and_then(recover_node)
        .unwrap_or_else(|| WidgetNode::Stack {
            direction: Default::default(),
            gap: None,
            children: Vec::new(),
        });
    let has_content = !matches!(&root, WidgetNode::Stack { children, .. } if children.is_empty());
    if !has_content && title.as_deref().is_none_or(|t| t.trim().is_empty()) {
        return None;
    }
    let spec = WidgetSpec {
        title,
        subtitle,
        root,
    };
    validate_widget_spec(&spec).ok()?;
    Some(PartialWidgetPreview {
        spec,
        is_complete: false,
    })
}

fn recover_node(val: &mut Value) -> Option<WidgetNode> {
    if let Ok(node) = serde_json::from_value::<WidgetNode>(val.clone()) {
        return Some(node);
    }
    let obj = val.as_object_mut()?;
    let kind = obj.get("type")?.as_str()?.to_owned();
    match kind.as_str() {
        "stack" | "grid" | "card" => {
            if let Some(children) = obj.get_mut("children").and_then(Value::as_array_mut) {
                let recovered: Vec<Value> = children
                    .iter_mut()
                    .filter_map(|child| {
                        recover_node(child).and_then(|n| serde_json::to_value(n).ok())
                    })
                    .collect();
                *children = recovered;
            } else {
                obj.insert("children".into(), Value::Array(Vec::new()));
            }
            serde_json::from_value::<WidgetNode>(Value::Object(obj.clone())).ok()
        }
        "tabs" => {
            let tabs = obj.get_mut("tabs")?.as_array_mut()?;
            let mut valid = Vec::new();
            for tab in tabs.iter_mut() {
                let Some(tobj) = tab.as_object_mut() else {
                    continue;
                };
                if !tobj
                    .get("label")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    continue;
                }
                let kids = tobj
                    .get_mut("children")
                    .and_then(Value::as_array_mut)
                    .map(|arr| {
                        arr.iter_mut()
                            .filter_map(|c| {
                                recover_node(c).and_then(|n| serde_json::to_value(n).ok())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut clean = Map::new();
                if let Some(id) = tobj.get("id").filter(|v| v.is_string()) {
                    clean.insert("id".into(), id.clone());
                }
                clean.insert("label".into(), tobj["label"].clone());
                clean.insert("children".into(), Value::Array(kids));
                valid.push(Value::Object(clean));
            }
            if valid.is_empty() {
                return None;
            }
            obj.insert("tabs".into(), Value::Array(valid));
            obj.remove("default_tab");
            serde_json::from_value::<WidgetNode>(Value::Object(obj.clone())).ok()
        }
        "chart" => {
            if let Some(series) = obj.get_mut("series").and_then(Value::as_array_mut) {
                for s in series.iter_mut() {
                    if let Some(data) = s.get_mut("data").and_then(Value::as_array_mut) {
                        data.retain(|pt| {
                            serde_json::from_value::<super::types::ChartPoint>(pt.clone()).is_ok()
                        });
                    }
                }
                series.retain(|s| {
                    serde_json::from_value::<super::types::ChartSeries>(s.clone()).is_ok()
                });
            }
            serde_json::from_value::<WidgetNode>(Value::Object(obj.clone())).ok()
        }
        "table" => {
            let cols = obj.get("columns")?.as_array()?.len();
            if cols == 0 {
                return None;
            }
            if let Some(rows) = obj.get_mut("rows").and_then(Value::as_array_mut) {
                rows.retain(|r| {
                    r.as_array().is_some_and(|cells| {
                        cells.len() == cols && cells.iter().all(Value::is_string)
                    })
                });
            }
            serde_json::from_value::<WidgetNode>(Value::Object(obj.clone())).ok()
        }
        _ => None,
    }
}

/// Closes an incomplete JSON prefix by stripping a trailing partial token/key and closing
/// open arrays and objects from a delimiter stack.
fn close_truncated_json(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with('{') {
        return None;
    }
    let mut stack: Vec<u8> = Vec::new();
    let mut in_str = false;
    let mut escape = false;
    let mut last_safe_end = 0usize;
    let mut safe_stack: Vec<u8> = Vec::new();
    for (idx, b) in trimmed.bytes().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                stack.push(b'}');
                last_safe_end = idx + 1;
                safe_stack.clone_from(&stack);
            }
            b'[' => {
                stack.push(b']');
                last_safe_end = idx + 1;
                safe_stack.clone_from(&stack);
            }
            b'}' | b']' => {
                if stack.pop() != Some(b) {
                    return None;
                }
                last_safe_end = idx + 1;
                safe_stack.clone_from(&stack);
            }
            b',' => {
                last_safe_end = idx;
                safe_stack.clone_from(&stack);
            }
            _ => {}
        }
    }
    // Try direct close first when not inside a string, then fall back to last_safe_end.
    if !in_str {
        let candidate = close_prefix(trimmed, &stack);
        if serde_json::from_str::<Value>(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    if last_safe_end == 0 {
        return None;
    }
    let prefix = trimmed.get(..last_safe_end)?;
    let candidate = close_prefix(prefix, &safe_stack);
    serde_json::from_str::<Value>(&candidate)
        .is_ok()
        .then_some(candidate)
}

fn close_prefix(prefix: &str, stack: &[u8]) -> String {
    let mut out = prefix.trim_end().to_owned();
    while out.ends_with(',') {
        out.pop();
        out = out.trim_end().to_owned();
    }
    for &close in stack.iter().rev() {
        out.push(close as char);
    }
    out
}
