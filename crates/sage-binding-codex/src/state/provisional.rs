use std::time::{Duration, Instant};

use sage_acp_core::PROVISIONAL_TURN_HANDOFF_MILLIS;
use sage_acp_protocol::intent::ExternalId;

use super::{
    AdapterError, ClientMessageId, CodexAdapter, ExternalKind, ScopedExternalId, TurnBinding,
    turn_starts::{StartState, TurnStart},
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ProvisionalTurn {
    pub(super) response_id: ExternalId,
    pub(super) started_id: Option<ExternalId>,
    pub(super) client_message_id: ClientMessageId,
    deadline: Instant,
}

pub(super) fn handoff_deadline() -> Instant {
    Instant::now() + Duration::from_millis(PROVISIONAL_TURN_HANDOFF_MILLIS)
}

impl CodexAdapter {
    pub(super) fn provision_response_turn(
        &mut self,
        request_id: u64,
        turn_id: &ExternalId,
        start: &TurnStart,
    ) -> Result<Option<(ScopedExternalId, TurnBinding)>, AdapterError> {
        if !self.active_observed_goal() || start.state != StartState::Pending {
            return Ok(None);
        }
        if self.provisional_turn.is_some()
            || self.active_turn.is_some()
            || self.turn_is_terminal(turn_id.as_str())
        {
            return Err(AdapterError::IdentityConflict);
        }
        self.provisional_turn = Some(ProvisionalTurn {
            response_id: turn_id.clone(),
            started_id: None,
            client_message_id: start.client_message_id.clone(),
            deadline: handoff_deadline(),
        });
        self.finish_turn_start_response(request_id)?;
        Ok(Some((
            self.scoped(ExternalKind::Turn, turn_id.clone()),
            TurnBinding::Provisional,
        )))
    }

    pub(crate) fn provisional_expired(&self) -> bool {
        (self.provisional_turn.as_ref()).is_some_and(|pending| Instant::now() >= pending.deadline)
            || self.action_handoff_expired()
    }

    pub(crate) fn has_provisional_turn(&self) -> bool {
        self.provisional_turn.is_some()
    }

    pub(crate) fn verify_provisional_user_message(
        &mut self,
        turn_id: &str,
        client_id: &str,
    ) -> Result<ScopedExternalId, AdapterError> {
        let pending = self.provisional_turn.as_ref();
        let pending = pending.ok_or(AdapterError::TurnIntentConflict)?;
        let client_message_id = pending.client_message_id.clone();
        let started = pending.started_id.clone().filter(|started| {
            started.as_str() == turn_id && client_message_id.as_str() == client_id
        });
        let started = started.ok_or(AdapterError::IdentityConflict)?;
        self.provisional_turn = None;
        Ok(self.begin_turn(started, client_message_id))
    }
}
