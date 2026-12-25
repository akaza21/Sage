use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use crate::state::{ExternalKind, PlanEntries};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{NormalizedPayload, NormalizedPlanEntry, NormalizedPlanState},
    lifecycle::ItemLifecycle,
};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode,
    support::{content, expect_thread_and_turn, identity, text},
};

pub(super) fn structured_plan(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    if adapter.turn_is_terminal(turn) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let Some(raw) = params.list("plan") else {
        super::super::record_unprojected("turn/plan/updated");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let cap = sage_acp_protocol::intent::MAX_PLAN_ENTRIES;
    let mut entries = Vec::with_capacity(raw.len().min(cap));
    for entry in raw.iter().take(cap) {
        let Some(entry) = entry.as_object() else {
            super::super::record_unprojected("turn/plan/updated");
            return Ok(IngressDisposition::IgnoredLate);
        };
        let state = match text(entry, "status", 32).ok() {
            Some("pending") => NormalizedPlanState::Pending,
            Some("inProgress" | "in_progress") => NormalizedPlanState::InProgress,
            Some("completed") => NormalizedPlanState::Completed,
            Some("failed" | "error") => NormalizedPlanState::Failed,
            Some("skipped" | "cancelled" | "canceled") => NormalizedPlanState::Skipped,
            _ => {
                super::super::record_unprojected("turn/plan/updated");
                return Ok(IngressDisposition::IgnoredLate);
            }
        };
        let Ok(step) = text(entry, "step", 512) else {
            super::super::record_unprojected("turn/plan/updated");
            return Ok(IngressDisposition::IgnoredLate);
        };
        entries.push(NormalizedPlanEntry {
            label: SafeText::new("planStep", step).map_err(content)?,
            state,
        });
    }
    let entries = BoundedVec::new("planEntries", entries).map_err(content)?;
    adapter.remember_turn_plan(entries.clone());
    Ok(event(adapter, turn, entries, ItemLifecycle::Streaming)?.into())
}

pub(super) fn event(
    adapter: &CodexAdapter,
    turn: &str,
    entries: PlanEntries,
    lifecycle: ItemLifecycle,
) -> Result<IncomingEvent, IngressError> {
    Ok(IncomingEvent::Item {
        id: adapter
            .scoped_in_turn(ExternalKind::Item, turn, "sage:turn-plan")
            .map_err(identity)?,
        lifecycle,
        tool_state: None,
        payload: NormalizedPayload::PlanEntries { entries },
        update_mode: ItemUpdateMode::Replace,
    })
}
