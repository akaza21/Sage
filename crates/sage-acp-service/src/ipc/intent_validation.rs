use sage_acp_protocol::lifecycle::TurnState;

pub use sage_acp_core::intent_validation::{IntentError, IntentSnapshot, validate_base_intent};

use super::{ActivateAcpSessionRequest, CancelAcpTurnRequest, SteerAcpTurnRequest};

pub fn validate_session_intent(
    request: &ActivateAcpSessionRequest,
    snapshot: &IntentSnapshot,
) -> Result<(), IntentError> {
    validate_base_intent(
        &request.project_id,
        request.project_generation,
        &request.chat_id,
        request.expected_projection_revision,
        snapshot,
    )?;
    if snapshot.session_id.as_ref() != Some(&request.session_id) {
        return Err(IntentError::ForeignSession);
    }
    if snapshot.runtime_epoch.is_some() {
        return Err(IntentError::StaleRuntimeEpoch);
    }
    Ok(())
}

pub fn validate_cancel_intent(
    request: &CancelAcpTurnRequest,
    snapshot: &IntentSnapshot,
) -> Result<(), IntentError> {
    if request.project_id != snapshot.project_id {
        return Err(IntentError::ForeignProject);
    }
    if request.project_generation != snapshot.project_generation {
        return Err(IntentError::StaleProjectGeneration);
    }
    if request.chat_id != snapshot.chat_id {
        return Err(IntentError::ForeignChat);
    }
    if request.expected_projection_revision > snapshot.projection_revision {
        return Err(IntentError::StaleProjectionRevision);
    }
    if snapshot.session_id.as_ref() != Some(&request.session_id) {
        return Err(IntentError::ForeignSession);
    }
    if snapshot.runtime_epoch != Some(request.runtime_epoch) {
        return Err(IntentError::StaleRuntimeEpoch);
    }
    if snapshot.turn_id.as_ref() != Some(&request.turn_id) {
        return Err(IntentError::ForeignTurn);
    }
    if !snapshot
        .turn_state
        .is_some_and(|state| state.can_transition_to(TurnState::Cancelling))
    {
        return Err(IntentError::UnexpectedTurnState);
    }
    if snapshot
        .turn_revision
        .is_none_or(|revision| revision < request.expected_turn_revision)
    {
        return Err(IntentError::StaleTurnRevision);
    }
    Ok(())
}

pub fn validate_steer_intent(
    request: &SteerAcpTurnRequest,
    snapshot: &IntentSnapshot,
) -> Result<(), IntentError> {
    if request.project_id != snapshot.project_id {
        return Err(IntentError::ForeignProject);
    }
    if request.project_generation != snapshot.project_generation {
        return Err(IntentError::StaleProjectGeneration);
    }
    if request.chat_id != snapshot.chat_id {
        return Err(IntentError::ForeignChat);
    }
    if request.expected_projection_revision > snapshot.projection_revision {
        return Err(IntentError::StaleProjectionRevision);
    }
    if snapshot.session_id.as_ref() != Some(&request.session_id) {
        return Err(IntentError::ForeignSession);
    }
    if snapshot.runtime_epoch != Some(request.runtime_epoch) {
        return Err(IntentError::StaleRuntimeEpoch);
    }
    if snapshot.turn_id.as_ref() != Some(&request.turn_id) {
        return Err(IntentError::ForeignTurn);
    }
    if !matches!(
        snapshot.turn_state,
        Some(
            TurnState::Sending
                | TurnState::Running
                | TurnState::WaitingModel
                | TurnState::WaitingTool
                | TurnState::WaitingApproval
                | TurnState::WaitingUser
        )
    ) {
        return Err(IntentError::UnexpectedTurnState);
    }
    if snapshot
        .turn_revision
        .is_none_or(|revision| revision < request.expected_turn_revision)
    {
        return Err(IntentError::StaleTurnRevision);
    }
    Ok(())
}
