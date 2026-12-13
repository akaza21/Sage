use crate::adapter_pump::{
    coalescer::NormalizedFact,
    error::AdapterPumpError,
    events::{DurableAdapterEvent, TurnScope},
    payload_degrade::fit_observation_meta,
};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

#[expect(
    clippy::too_many_arguments,
    reason = "forwards AdapterEvent::ChildLiveItem fields directly"
)]
pub(super) fn normalize_child_live(
    external_session_id: &ExternalId,
    scope: TurnScope,
    child_thread_id: ExternalId,
    child_turn_id: ExternalId,
    item_id: ExternalId,
    role: Option<ChildTextRole>,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
    now_millis: i64,
) -> Result<Option<NormalizedFact>, AdapterPumpError> {
    if child_thread_id == *external_session_id {
        tracing::warn!("Dropping self-referential child live item");
        return Ok(None);
    }
    let (payload, payload_digest, payload_bytes, exact_payload_bytes) =
        fit_observation_meta(payload)?;
    Ok(Some(NormalizedFact {
        event: DurableAdapterEvent::ChildLiveItem {
            scope,
            child_thread_id,
            child_turn_id,
            item_id,
            role,
            lifecycle,
            tool_state,
            payload,
            payload_digest,
            now_millis,
        },
        payload_bytes,
        exact_payload_bytes,
    }))
}

pub(super) fn normalize_child_turn_status(
    external_session_id: &ExternalId,
    scope: TurnScope,
    child_thread_id: ExternalId,
    child_turn_id: ExternalId,
    status: TurnState,
    now_millis: i64,
) -> Result<Option<NormalizedFact>, AdapterPumpError> {
    if child_thread_id == *external_session_id {
        tracing::warn!("Dropping self-referential child turn status");
        return Ok(None);
    }
    Ok(Some(NormalizedFact::new(
        DurableAdapterEvent::ChildTurnStatus {
            scope,
            child_thread_id,
            child_turn_id,
            status,
            now_millis,
        },
        64,
    )))
}
