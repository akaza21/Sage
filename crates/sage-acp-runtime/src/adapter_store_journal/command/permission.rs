use crate::{
    adapter_pump::DurableAdapterEvent, adapter_pump::JournalRejectReason,
    adapter_pump::PumpJournalError,
};
use sage_acp_core::PumpIntent;
use sage_acp_store::{AdapterInboundEvent, RequestStateCommand};
use sage_core::limits::LIMITS;

use super::{digest, hex, scope_heap_bytes, verify_scope};

pub(super) fn event_bytes(
    intent: &PumpIntent,
    event: &DurableAdapterEvent,
) -> Result<usize, PumpJournalError> {
    match event {
        DurableAdapterEvent::PermissionRequest { intent: deny, .. } => {
            if deny.owner != intent.owner
                || deny.turn_id != intent.active_turn.turn_id
                || deny.binding_digest != hex(&intent.binding_digest)
                || deny.normalized_payload_json.len()
                    > LIMITS.wire.permission_payload_bytes as usize
                || digest(deny.normalized_payload_json.as_bytes()) != deny.normalized_payload_digest
            {
                return Err(PumpJournalError::Rejected(
                    JournalRejectReason::ScopeOrShape,
                ));
            }
            Ok(deny.request_id.as_str().len()
                + deny.owner.id_bytes()
                + deny.turn_id.as_str().len()
                + deny.external_request_id.as_str().len()
                + deny.binding_digest.len()
                + deny.normalized_payload_json.len()
                + deny.payload_digest.len()
                + deny.normalized_payload_digest.len())
        }
        DurableAdapterEvent::PermissionResolved {
            scope,
            request_id,
            state,
            ..
        } => {
            verify_scope(intent, scope)?;
            if !state.is_terminal() {
                return Err(PumpJournalError::Rejected(
                    JournalRejectReason::ScopeOrShape,
                ));
            }
            Ok(scope_heap_bytes(scope) + request_id.as_str().len())
        }
        _ => Err(PumpJournalError::Rejected(
            JournalRejectReason::ScopeOrShape,
        )),
    }
}

pub(super) fn convert(event: DurableAdapterEvent) -> Result<AdapterInboundEvent, PumpJournalError> {
    match event {
        DurableAdapterEvent::PermissionRequest { intent, now_millis } => {
            Ok(AdapterInboundEvent::PermissionRequest { intent, now_millis })
        }
        DurableAdapterEvent::PermissionResolved {
            scope,
            request_id,
            state,
            now_millis,
        } => Ok(AdapterInboundEvent::PermissionResolved(
            RequestStateCommand {
                owner: scope.owner,
                turn_id: scope.turn_id,
                request_id,
                state,
                kept_answers: None,
                user_deny_note: None,
                now_millis,
            },
        )),
        _ => Err(PumpJournalError::Rejected(
            JournalRejectReason::ScopeOrShape,
        )),
    }
}
