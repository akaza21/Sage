use serde_json::Value;

use sage_acp_core::normalized_label_text;
use sage_acp_protocol::intent::{MAX_PLAN_ENTRIES, NormalizedPlanEntry, NormalizedPlanState};

pub(crate) const PI_PLAN_ITEM_ID: &str = "sage:turn-plan";
const MAX_BRIDGE_PLAN_BYTES: usize = 32_768;

pub(crate) fn parse_bridge_plan(value: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    let raw = value
        .get("statusText")
        .and_then(Value::as_str)
        .filter(|body| body.len() <= MAX_BRIDGE_PLAN_BYTES)?;
    let parsed: Value = serde_json::from_str(raw).ok()?;
    if parsed.get("version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let items = parsed.get("entries").and_then(Value::as_array)?;
    parse_plan_entries(items)
}

pub(crate) fn tool_end_plan(value: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    let name = value
        .get("toolName")
        .or_else(|| value.get("tool_name"))
        .and_then(Value::as_str)?;
    extract_external_todo_plan(name, value.get("result"))
}

pub(crate) fn extract_external_todo_plan(
    tool_name: &str,
    result: Option<&Value>,
) -> Option<Vec<NormalizedPlanEntry>> {
    let lower = tool_name.to_ascii_lowercase();
    let looks_like_todo = matches!(
        lower.as_str(),
        "todo"
            | "todos"
            | "todowrite"
            | "update_steps"
            | "pi_todo"
            | "pi-todo"
            | "rpiv_todo"
            | "rpiv-todo"
    ) || lower.ends_with("_todo")
        || lower.ends_with("-todo")
        || lower.ends_with("_todos");
    let details = result?.get("details").and_then(Value::as_object);
    let candidate = details
        .and_then(|d| {
            d.get("todos")
                .or_else(|| d.get("steps"))
                .or_else(|| d.get("items"))
        })
        .and_then(Value::as_array);
    let items = match candidate {
        Some(items) if looks_like_todo || details.is_some_and(|d| d.contains_key("todos")) => items,
        _ => return None,
    };
    parse_plan_entries(items)
}

fn parse_plan_entries(items: &[Value]) -> Option<Vec<NormalizedPlanEntry>> {
    let mut out = Vec::with_capacity(items.len().min(MAX_PLAN_ENTRIES));
    for item in items.iter().take(MAX_PLAN_ENTRIES) {
        let obj = item.as_object()?;
        let raw_label = obj
            .get("label")
            .or_else(|| obj.get("text"))
            .or_else(|| obj.get("title"))
            .or_else(|| obj.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())?;
        let state = parse_entry_state(obj);
        let label = normalized_label_text::<512>("planEntry", raw_label).ok()?;
        out.push(NormalizedPlanEntry { label, state });
    }
    Some(out)
}

fn parse_entry_state(obj: &serde_json::Map<String, Value>) -> NormalizedPlanState {
    if let Some(raw) = obj
        .get("status")
        .or_else(|| obj.get("state"))
        .and_then(Value::as_str)
    {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "in_progress" | "inprogress" | "running" | "active" => NormalizedPlanState::InProgress,
            "completed" | "complete" | "done" => NormalizedPlanState::Completed,
            "failed" | "fail" | "error" => NormalizedPlanState::Failed,
            "skipped" | "cancelled" | "canceled" => NormalizedPlanState::Skipped,
            _ => NormalizedPlanState::Pending,
        };
    }
    if obj.get("done").and_then(Value::as_bool) == Some(true)
        || obj.get("completed").and_then(Value::as_bool) == Some(true)
    {
        return NormalizedPlanState::Completed;
    }
    NormalizedPlanState::Pending
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_bridge_plan_status_payload() {
        let payload = json!({
            "statusText": json!({
                "version": 1,
                "entries": [
                    { "label": "Inspect crate", "status": "completed" },
                    { "label": "Run tests", "status": "in_progress" },
                    { "label": "Ship fix", "status": "pending" }
                ]
            }).to_string()
        });
        let entries = parse_bridge_plan(&payload).expect("plan entries");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].label.as_str(), "Inspect crate");
        assert_eq!(entries[0].state, NormalizedPlanState::Completed);
        assert_eq!(entries[1].state, NormalizedPlanState::InProgress);
        assert_eq!(entries[2].state, NormalizedPlanState::Pending);
    }

    #[test]
    fn projects_external_pi_todo_extension_details() {
        let result = json!({
            "content": [{ "type": "text", "text": "Updated todo list" }],
            "details": {
                "todos": [
                    { "id": 1, "text": "Read spec", "done": true },
                    { "id": 2, "text": "Write parser", "done": false }
                ]
            }
        });
        let entries = extract_external_todo_plan("todo", Some(&result)).expect("external todos");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].label.as_str(), "Read spec");
        assert_eq!(entries[0].state, NormalizedPlanState::Completed);
        assert_eq!(entries[1].label.as_str(), "Write parser");
        assert_eq!(entries[1].state, NormalizedPlanState::Pending);
    }
}
