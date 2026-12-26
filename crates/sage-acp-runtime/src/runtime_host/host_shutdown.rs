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
        for command in [
            HostCommand::State,
            HostCommand::AcceptDurableCompleted,
            HostCommand::BeginPark,
            HostCommand::FinishPark,
        ] {
            let begins_park = matches!(command, HostCommand::BeginPark);
            let finishes_park = matches!(command, HostCommand::FinishPark);
            match self.submit_until(command, deadline) {
                Err(HostError::Intent) if begins_park => break,
                Err(HostError::Intent) if !finishes_park => {}
                Ok(_) | Err(HostError::Closed | HostError::State) => {}
                Err(error) => return Err(error),
            }
        }
        self.shutdown_before(deadline)
    }

    pub(crate) fn shutdown_before(&self, deadline: Instant) -> Result<(), HostError> {
        match self.lifecycle.load(Ordering::Acquire) {
            HOST_JOINED => return Ok(()),
            HOST_AWAITING_EXIT | HOST_SHUTDOWN_ACKNOWLEDGED => {
                return self.join_before(deadline);
            }
            HOST_RUNNING => {}
            _ => return Err(HostError::RecoveryRequired),
        }
        match self.outcome_until(HostCommand::Shutdown, deadline)? {
            HostOutcome::Shutdown => {
                self.lifecycle
                    .store(HOST_SHUTDOWN_ACKNOWLEDGED, Ordering::Release);
                self.join_before(deadline)
            }
            _ => Err(HostError::State),
        }
    }
}
