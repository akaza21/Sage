use sage_acp_protocol::intent::ExternalId;
use sage_core::limits::LIMITS;

use super::{AdapterError, ClientMessageId};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum StartState {
    Pending,
    Active(ExternalId),
    Terminal(ExternalId),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TurnStart {
    request_id: u64,
    pub(super) client_message_id: ClientMessageId,
    pub(super) state: StartState,
}

impl TurnStart {
    fn is_pending(&self) -> bool {
        self.state == StartState::Pending
    }

    fn turn(&self) -> Option<&ExternalId> {
        match &self.state {
            StartState::Pending => None,
            StartState::Active(turn) | StartState::Terminal(turn) => Some(turn),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TurnStarts(Vec<TurnStart>);

impl TurnStarts {
    pub(super) fn has_pending(&self) -> bool {
        self.0.iter().any(TurnStart::is_pending)
    }

    pub(super) fn knows(&self, turn: &ExternalId) -> bool {
        self.of_turn(turn).is_some()
    }

    fn of_turn(&self, turn: &ExternalId) -> Option<&TurnStart> {
        self.0.iter().find(|start| start.turn() == Some(turn))
    }

    pub(super) fn find(&self, request_id: u64) -> Result<TurnStart, AdapterError> {
        let start = self.0.iter().find(|start| start.request_id == request_id);
        start.cloned().ok_or(AdapterError::TurnIntentConflict)
    }

    pub(super) fn is_pending(&self, request_id: u64) -> bool {
        self.find(request_id).is_ok_and(|start| start.is_pending())
    }

    pub(super) fn register(&mut self, request_id: u64, client_message_id: ClientMessageId) {
        debug_assert!(self.0.len() < LIMITS.queues.outstanding_rpc_per_session as usize);
        debug_assert!(self.find(request_id).is_err() && !self.has_pending());
        self.0.push(TurnStart {
            request_id,
            client_message_id,
            state: StartState::Pending,
        });
    }

    pub(super) fn observe(&mut self, turn: &ExternalId) -> Result<TurnStart, AdapterError> {
        if let Some(known) = self.of_turn(turn) {
            return Ok(known.clone());
        }
        let pending = self.0.iter_mut().find(|start| start.is_pending());
        let pending = pending.ok_or(AdapterError::TurnIntentConflict)?;
        let before = pending.clone();
        pending.state = StartState::Active(turn.clone());
        Ok(before)
    }

    pub(super) fn response(
        &self,
        request_id: u64,
        turn: &ExternalId,
    ) -> Result<TurnStart, AdapterError> {
        let start = self.find(request_id)?;
        let conflicts = match start.turn() {
            Some(known) => known != turn,
            None => self.knows(turn),
        };
        if conflicts {
            return Err(AdapterError::IdentityConflict);
        }
        Ok(start)
    }

    pub(super) fn discard_pending(&mut self, request_id: u64) -> Result<(), AdapterError> {
        if !self.is_pending(request_id) {
            return Err(AdapterError::TurnIntentConflict);
        }
        self.consume(request_id)
    }

    pub(super) fn consume(&mut self, request_id: u64) -> Result<(), AdapterError> {
        self.find(request_id)?;
        self.0.retain(|start| start.request_id != request_id);
        Ok(())
    }

    pub(super) fn mark_terminal(&mut self, turn: &ExternalId) {
        let active = StartState::Active(turn.clone());
        if let Some(start) = self.0.iter_mut().find(|start| start.state == active) {
            start.state = StartState::Terminal(turn.clone());
        }
    }
}
