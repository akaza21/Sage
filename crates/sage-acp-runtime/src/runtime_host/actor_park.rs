use std::time::Instant;

use super::super::types::{HostError, HostOutcome, HostState, RuntimeEngine};
use super::Actor;

impl<E: RuntimeEngine> Actor<E> {
    pub(super) fn accept_durable_completed(&mut self) -> Result<HostOutcome, HostError> {
        if self.state == HostState::Running {
            match self.engine.accept_latest_completed() {
                Ok(()) => self.end_turn(),
                Err(HostError::Closed | HostError::State | HostError::Intent) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(HostOutcome::TurnTerminal)
    }

    pub(super) fn shutdown(&mut self, deadline: Instant) -> Result<HostOutcome, HostError> {
        self.engine
            .shutdown(deadline)
            .inspect_err(|_| self.state = HostState::Recovery)?;
        self.end_session(HostState::Closed);
        Ok(HostOutcome::Shutdown)
    }
}
