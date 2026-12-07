use std::time::{Duration, Instant};

use sage_acp_core::adapter::PROVISIONAL_TURN_HANDOFF_MILLIS;

use super::{AdapterError, CodexAdapter, RequestKind, TurnStartFailure};

mod native_turn;
pub(super) use native_turn::NativeTurn;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ActionHandoff {
    request_id: u64,
    deadline: Instant,
}

impl CodexAdapter {
    pub(crate) fn accept_compact_response(&mut self, id: u64) -> Result<(), AdapterError> {
        if self.pending_kind(id) != Some(RequestKind::Compact) {
            return Err(AdapterError::TurnIntentConflict);
        }
        if !self.turn_start_correlations.is_pending(id) {
            return self.finish_turn_start_response(id);
        }
        if self.action_handoff.is_some() {
            return Err(AdapterError::TurnIntentConflict);
        }
        self.take_pending(id);
        self.action_handoff = Some(ActionHandoff {
            request_id: id,
            deadline: Instant::now() + Duration::from_millis(PROVISIONAL_TURN_HANDOFF_MILLIS),
        });
        Ok(())
    }

    pub(super) fn retire_action_handoff(&mut self) -> Result<(), AdapterError> {
        match self.action_handoff.take() {
            Some(handoff) => self.turn_start_correlations.consume(handoff.request_id),
            None => Ok(()),
        }
    }

    pub(super) fn fail_action_handoff(&mut self) -> Result<TurnStartFailure, AdapterError> {
        let handoff = self
            .action_handoff
            .take()
            .ok_or(AdapterError::TurnIntentConflict)?;
        self.deferred_interrupt = false;
        let failure = self.fail_correlation(handoff.request_id)?;
        self.turn_start_correlations.consume(handoff.request_id)?;
        Ok(failure)
    }

    pub(crate) fn has_action_handoff(&self) -> bool {
        self.action_handoff.is_some()
    }

    pub(super) fn action_handoff_expired(&self) -> bool {
        self.action_handoff
            .as_ref()
            .is_some_and(|handoff| Instant::now() >= handoff.deadline)
    }

    pub fn defer_cancel(&mut self) -> bool {
        if self.active_turn_id.is_some() || !self.turn_start_correlations.has_pending() {
            return false;
        }
        self.deferred_interrupt = true;
        true
    }

    pub(crate) fn take_deferred_interrupt(&mut self) -> bool {
        if !self.deferred_interrupt || self.active_turn_id.is_none() {
            return false;
        }
        self.deferred_interrupt = false;
        true
    }
}
