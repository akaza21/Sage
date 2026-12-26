use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use crate::state::PlanEntries;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{MAX_PLAN_ENTRIES, NormalizedPayload, NormalizedPlanEntry, NormalizedPlanState},
    lifecycle::ItemLifecycle,
};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError,
    support::{expect_thread_and_turn, text},
    unprojected,
};
use super::items::current_item;

pub(super) fn structured_plan(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    if adapter.turn_is_terminal(turn) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let entries = params.list("plan").and_then(|plan| {
        plan.iter()
            .take(MAX_PLAN_ENTRIES)
            .map(entry)
            .collect::<Option<Vec<_>>>()
    });
    let Some(entries) = entries else {
        return unprojected("turn/plan/updated");
    };
    let entries = BoundedVec::new("planEntries", entries)?;
    adapter.remember_turn_plan(entries.clone());
    Ok(event(adapter, turn, entries, ItemLifecycle::Streaming)?.into())
}

fn entry(value: &Value) -> Option<NormalizedPlanEntry> {
    let entry = value.as_object()?;
    let state = match text(entry, "status", 32).ok()? {
        "pending" => NormalizedPlanState::Pending,
        "inProgress" | "in_progress" => NormalizedPlanState::InProgress,
        "completed" => NormalizedPlanState::Completed,
        "failed" | "error" => NormalizedPlanState::Failed,
        "skipped" | "cancelled" | "canceled" => NormalizedPlanState::Skipped,
        _ => return None,
    };
    let label = SafeText::new("planStep", text(entry, "step", 512).ok()?).ok()?;
    Some(NormalizedPlanEntry { label, state })
}

pub(super) fn event(
    adapter: &CodexAdapter,
    turn: &str,
    entries: PlanEntries,
    lifecycle: ItemLifecycle,
) -> Result<IncomingEvent, IngressError> {
    let payload = NormalizedPayload::PlanEntries { entries };
    current_item(adapter, turn, "sage:turn-plan", lifecycle, None, payload)
}
