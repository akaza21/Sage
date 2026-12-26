use std::{sync::atomic::Ordering, time::Instant};

use super::host::{
    HOST_AWAITING_EXIT, HOST_JOINED, HOST_RUNNING, HOST_SHUTDOWN_ACKNOWLEDGED, RuntimeHost,
};
use super::types::{HostCommand, HostError, HostOutcome};

impl RuntimeHost {
    pub fn close_deadline() -> Instant {
        Instant::now() + sage_acp_core::close_budget()
    }

    pub fn shutdown(&self, deadline: Instant) -> Result<(), HostError> {
        if self.lifecycle.load(Ordering::Acquire) != HOST_RUNNING {
            return self.shutdown_before(deadline);
        }
        match self.submit_with_timeout(
            HostCommand::State,
            deadline.saturating_duration_since(Instant::now()),
        ) {
            Ok(_) | Err(HostError::Closed | HostError::State | HostError::Intent) => {}
            Err(error) => return Err(error),
        }
        match self.outcome_with_timeout(
            HostCommand::AcceptDurableCompleted,
            deadline.saturating_duration_since(Instant::now()),
        ) {
            Ok(_) | Err(HostError::Closed | HostError::State | HostError::Intent) => {}
            Err(error) => return Err(error),
        }
        match self.outcome_with_timeout(
            HostCommand::BeginPark,
            deadline.saturating_duration_since(Instant::now()),
        ) {
            Ok(_) | Err(HostError::Closed | HostError::State) => {}
            Err(HostError::Intent) => {
                return self.shutdown_before(deadline);
            }
            Err(error) => return Err(error),
        }
        match self.outcome_with_timeout(
            HostCommand::FinishPark,
            deadline.saturating_duration_since(Instant::now()),
        ) {
            Ok(_) | Err(HostError::Closed | HostError::State) => {}
            Err(error) => return Err(error),
        }
        self.shutdown_before(deadline)
    }

    pub(crate) fn shutdown_before(&self, deadline: Instant) -> Result<(), HostError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match self.lifecycle.load(Ordering::Acquire) {
            HOST_JOINED => return Ok(()),
            HOST_AWAITING_EXIT | HOST_SHUTDOWN_ACKNOWLEDGED => {
                return self.join_with_timeout(remaining);
            }
            HOST_RUNNING => {}
            _ => return Err(HostError::RecoveryRequired),
        }
        match self.outcome_with_timeout(HostCommand::Shutdown, remaining)? {
            HostOutcome::Shutdown => {
                self.lifecycle
                    .store(HOST_SHUTDOWN_ACKNOWLEDGED, Ordering::Release);
                self.join_with_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            _ => Err(HostError::State),
        }
    }
}
