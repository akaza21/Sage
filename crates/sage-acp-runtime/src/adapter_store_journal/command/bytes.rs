use crate::adapter_pump::TurnScope;
use sage_acp_core::PumpIntent;

pub(super) fn owner_bytes(intent: &PumpIntent) -> usize {
    intent.owner.id_bytes()
        + intent.active_turn.turn_id.as_str().len()
        + intent.external_session_id.as_str().len()
        + intent.binding_digest.len() * 2
}

pub(crate) fn scope_heap_bytes(scope: &TurnScope) -> usize {
    scope.owner.id_bytes() + scope.turn_id.as_str().len() + scope.binding_digest.len()
}
