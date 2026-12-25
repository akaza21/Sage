use crate::{
    adapter_pump::JournalRejectReason, adapter_pump::PumpJournalError, adapter_pump::SessionScope,
};
use sage_acp_core::PumpIntent;
use sage_acp_protocol::intent::session_event::SessionScopedEvent;
use sage_acp_store::{AdapterInboundEvent, SessionEventCommand};

use super::command::hex;

pub(super) fn event_bytes(
    intent: &PumpIntent,
    scope: &SessionScope,
    event: &SessionScopedEvent,
) -> Result<usize, PumpJournalError> {
    if scope.owner != intent.owner || scope.binding_digest != hex(&intent.binding_digest) {
        return Err(PumpJournalError::Rejected(
            JournalRejectReason::ScopeOrShape,
        ));
    }
    let event_bytes = serde_json::to_vec(event)
        .map_err(|_| PumpJournalError::Rejected(JournalRejectReason::ScopeOrShape))?
        .len();
    Ok(scope.owner.id_bytes() + scope.binding_digest.len() + event_bytes)
}

pub(super) fn convert(event: SessionScopedEvent, now_millis: i64) -> AdapterInboundEvent {
    AdapterInboundEvent::Session(SessionEventCommand { event, now_millis })
}
