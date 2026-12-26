use serde_json::Value;

use sage_acp_core::{MessageFields, normalized_label_text};
use sage_acp_protocol::intent::{MAX_PLAN_ENTRIES, NormalizedPlanEntry, NormalizedPlanState};

pub(crate) const PI_PLAN_ITEM_ID: &str = "sage:turn-plan";
const MAX_BRIDGE_PLAN_BYTES: usize = 32_768;

pub(crate) fn parse_bridge_plan(value: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    let raw = value
        .text("statusText")
        .filter(|body| body.len() <= MAX_BRIDGE_PLAN_BYTES)?;
    let parsed: Value = serde_json::from_str(raw).ok()?;
    if parsed.number("version") != Some(1) {
        return None;
    }
    let items = parsed.list("entries")?;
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
    if obj.flag("done") == Some(true) || obj.flag("completed") == Some(true) {
        return NormalizedPlanState::Completed;
    }
    NormalizedPlanState::Pending
}
