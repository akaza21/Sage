use std::{future::Future, pin::Pin};

use crate::{JournalError, SessionCoordinatorError, SessionTreeLease};
use sage_acp_store::{CompleteActivationCommand, StoreError};

use super::{ActivationJournal, ActivationJournalError, ActivationReceipt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorActivationHandoff {
    Ready,
    BootstrapRequired,
    RecoveryRequired,
}

pub enum CoordinatorShutdownHandoff {
    Activation(SessionTreeLease),
    Runtime(SessionTreeLease),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Ready,
    BootstrapRequired,
    RecoveryRequired,
    Rejected,
}

pub struct CoordinatorActivationJournal {
    lease: SessionTreeLease,
    state: State,
}

impl CoordinatorActivationJournal {
    pub fn new(lease: SessionTreeLease) -> Self {
        Self {
            lease,
            state: State::Pending,
        }
    }

    pub fn lease(&self) -> &SessionTreeLease {
        &self.lease
    }

    pub(crate) fn ready_lease(&mut self) -> Option<&mut SessionTreeLease> {
        (self.state == State::Ready).then_some(&mut self.lease)
    }

    pub fn into_lease(self) -> SessionTreeLease {
        self.lease
    }

    pub fn handoff(&self) -> Option<CoordinatorActivationHandoff> {
        match self.state {
            State::Ready => Some(CoordinatorActivationHandoff::Ready),
            State::BootstrapRequired => Some(CoordinatorActivationHandoff::BootstrapRequired),
            State::RecoveryRequired => Some(CoordinatorActivationHandoff::RecoveryRequired),
            State::Pending | State::Rejected => None,
        }
    }

    pub fn into_teardown_lease(self) -> Result<SessionTreeLease, Box<Self>> {
        let released = self.handoff().is_none();
        self.into_lease_if(released)
    }

    pub fn into_shutdown_handoff(self) -> CoordinatorShutdownHandoff {
        if self.handoff().is_none() {
            CoordinatorShutdownHandoff::Activation(self.lease)
        } else {
            CoordinatorShutdownHandoff::Runtime(self.lease)
        }
    }

    pub fn into_pending_lease(self) -> Result<SessionTreeLease, Box<Self>> {
        let pending = self.state == State::Pending;
        self.into_lease_if(pending)
    }

    pub fn into_recovery_lease(self) -> Result<SessionTreeLease, Box<Self>> {
        let recovering = matches!(
            self.state,
            State::BootstrapRequired | State::RecoveryRequired
        );
        self.into_lease_if(recovering)
    }

    fn into_lease_if(self, allowed: bool) -> Result<SessionTreeLease, Box<Self>> {
        if allowed {
            Ok(self.lease)
        } else {
            Err(Box::new(self))
        }
    }
}

impl ActivationJournal for CoordinatorActivationJournal {
    fn commit_ready<'a>(
        &'a mut self,
        command: CompleteActivationCommand,
    ) -> Pin<Box<dyn Future<Output = Result<ActivationReceipt, ActivationJournalError>> + Send + 'a>>
    {
        Box::pin(async move {
            if self.state != State::Pending {
                return Err(ActivationJournalError::Rejected);
            }
            match self.lease.complete_activation(command).await {
                Ok(mutation) => {
                    self.state = State::Ready;
                    Ok(ActivationReceipt {
                        projection_revision: mutation.projection_revision,
                    })
                }
                Err(error) => {
                    let mapped = map_error(error);
                    self.state = match mapped {
                        ActivationJournalError::BootstrapRequired => State::BootstrapRequired,
                        ActivationJournalError::CommitUnknown
                        | ActivationJournalError::RecoveryRequired => State::RecoveryRequired,
                        ActivationJournalError::Rejected => State::Rejected,
                    };
                    Err(mapped)
                }
            }
        })
    }
}

fn map_error(error: SessionCoordinatorError) -> ActivationJournalError {
    match error {
        SessionCoordinatorError::BootstrapRequired => ActivationJournalError::BootstrapRequired,
        SessionCoordinatorError::Projection(_)
        | SessionCoordinatorError::JournalProtocol
        | SessionCoordinatorError::Scheduler(_)
        | SessionCoordinatorError::Journal(JournalError::Closed) => {
            ActivationJournalError::RecoveryRequired
        }
        SessionCoordinatorError::Journal(JournalError::Store(StoreError::CommitUnknown)) => {
            ActivationJournalError::CommitUnknown
        }
        SessionCoordinatorError::Journal(
            JournalError::Capacity { .. }
            | JournalError::BatchLimit
            | JournalError::SequenceExhausted
            | JournalError::Deadline
            | JournalError::Store(_),
        )
        | SessionCoordinatorError::Intent
        | SessionCoordinatorError::Converged => ActivationJournalError::Rejected,
    }
}
