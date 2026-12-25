use crate::CoordinatorZeroToken;
use crate::SqliteAdapterBatchJournal;
use crate::{AdapterBatchJournal, SessionCoordinatorError, SessionTreeLease, ZeroProcessProof};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{CloseSessionCommand, FinalizeCloseCommand, SendObservation, SessionMutation};

use super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, ZeroProcessHandoff,
    ZeroProofOf,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerZeroProof {
    owner: RuntimeOwner,
    token: u64,
}

impl WorkerZeroProof {
    pub(super) fn new(owner: RuntimeOwner, token: u64) -> Result<Self, CloseError> {
        if token == 0 {
            return Err(CloseError::Proof);
        }
        Ok(Self { owner, token })
    }

    pub(super) fn actual_bytes(&self) -> Option<usize> {
        self.owner
            .project_id
            .as_str()
            .len()
            .checked_add(self.owner.chat_id.as_str().len())?
            .checked_add(self.owner.session_id.as_str().len())?
            .checked_add(std::mem::size_of::<u64>() * 2)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CloseError {
    #[error("the close command is stale or foreign")]
    Intent,
    #[error("the session close transition failed")]
    Session(#[from] SessionCoordinatorError),
    #[error("the activation handoff is not ready for close")]
    Activation,
    #[error("the prepared Turn close transition failed")]
    Turn(#[from] crate::CoordinatorError),
    #[error("the active Turn close transition failed")]
    Write(PreparedWriteError),
    #[error("the process tree close transition failed")]
    Driver(DriverError),
    #[error("the zero-process proof token is invalid or exhausted")]
    Proof,
}

pub struct CloseFailure<S> {
    pub state: S,
    pub error: CloseError,
}

pub struct ClosingProcessWrite<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    active: PreparedProcessWrite<H, J>,
    command: CloseSessionCommand,
}

pub struct ActiveCloseBeginState<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    active: PreparedProcessWrite<H, J>,
    command: CloseSessionCommand,
    close_committed: bool,
    cancel_committed: bool,
    cancel_dispatched: bool,
    cancel_delivery_ambiguous: bool,
    durable_mutation_unknown: bool,
    authoritative_projection: Option<sage_acp_protocol::contract::ProjectionRevision>,
}

pub struct ZeroCloseState<H: HarnessProcess, J: AdapterBatchJournal = SqliteAdapterBatchJournal> {
    active: PreparedProcessWrite<H, J>,
    lease: SessionTreeLease,
    proof: Option<RetainedProof<ZeroProofOf<H>>>,
    command: CloseSessionCommand,
    receipt: WorkerZeroProof,
}

/// The proof that no process is left, kept across a failed final step so the
/// step can be repeated.
pub(super) enum RetainedProof<Native> {
    Native(Native),
    Validated(ZeroProcessProof),
}

impl<Native: CoordinatorZeroToken> RetainedProof<Native> {
    fn take_validated(
        slot: &mut Option<Self>,
        owner: &RuntimeOwner,
    ) -> Result<ZeroProcessProof, CloseError> {
        match slot.take().ok_or(CloseError::Proof)? {
            Self::Validated(proof) => Ok(proof),
            Self::Native(native) => {
                native
                    .try_into_coordinator_proof(owner.clone())
                    .map_err(|(native, error)| {
                        *slot = Some(Self::Native(native));
                        CloseError::Driver(error)
                    })
            }
        }
    }

    pub(super) async fn finalize(
        slot: &mut Option<Self>,
        lease: &mut SessionTreeLease,
        command: &CloseSessionCommand,
    ) -> Result<(), CloseError> {
        let proof = Self::take_validated(slot, lease.owner())?;
        let request = FinalizeCloseCommand {
            request: command.clone(),
        };
        let finalized = lease
            .finalize_close_after_zero_process_retained(request, proof)
            .await;
        Self::settle(slot, finalized)
    }

    pub(super) async fn park(
        slot: &mut Option<Self>,
        lease: &mut SessionTreeLease,
    ) -> Result<(), CloseError> {
        let proof = Self::take_validated(slot, lease.owner())?;
        let parked = lease.park_after_shutdown(proof).await;
        Self::settle(slot, parked)
    }

    fn settle(
        slot: &mut Option<Self>,
        result: Result<SessionMutation, (SessionCoordinatorError, ZeroProcessProof)>,
    ) -> Result<(), CloseError> {
        result.map(drop).map_err(|(error, proof)| {
            *slot = Some(Self::Validated(proof));
            error.into()
        })
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ActiveCloseBeginState<H, J> {
    pub fn new(mut active: PreparedProcessWrite<H, J>, command: CloseSessionCommand) -> Self {
        let cancel_committed = active.cancel_intent().is_some();
        let cancel_dispatched = active.cancel_was_dispatched();
        let cancel_delivery_ambiguous = active.cancel_requires_convergence();
        if active.turn.driver.take_durable_mutation_unknown() {
            active = active.mark_durable_mutation_unknown();
        }
        let durable_mutation_unknown = active.durable_mutation_unknown();
        Self {
            active,
            command,
            close_committed: false,
            cancel_committed,
            cancel_dispatched,
            cancel_delivery_ambiguous,
            durable_mutation_unknown,
            authoritative_projection: None,
        }
    }

    pub(crate) fn command(&self) -> &CloseSessionCommand {
        &self.command
    }

    pub async fn begin(mut self) -> Result<ClosingProcessWrite<H, J>, Box<CloseFailure<Self>>> {
        let owner = self.active.turn.driver.runtime_owner().clone();
        if !self.command.is_for(&owner) {
            return Err(failure(self, CloseError::Intent));
        }
        if self.durable_mutation_unknown {
            let (active, mutation) = match self
                .active
                .reconcile_durable_mutation_unknown(self.command.now_millis)
                .await
            {
                Ok(value) => value,
                Err(write) => {
                    self.active = write.state;
                    return Err(failure(self, CloseError::Write(write.error)));
                }
            };
            self.active = active;
            self.authoritative_projection = Some(mutation.projection_revision);
            self.durable_mutation_unknown = false;
        }
        if !self.close_committed {
            let mut durable_command = self.command.clone();
            if let Some(projection) = self.authoritative_projection {
                durable_command.expected_projection_revision = projection;
            }
            let close_result = match self.active.turn.driver.lease.as_mut() {
                Some(lease) => lease.close_session(durable_command).await,
                None => return Err(failure(self, CloseError::Driver(DriverError::Tree))),
            };
            if let Err(error) = close_result {
                return Err(failure(self, error.into()));
            }
            self.close_committed = true;
        }
        self.active = match self.active.accept_latest_durable_terminal() {
            Ok(active) => active,
            Err(write) => {
                self.active = write.state;
                return Err(failure(self, CloseError::Write(write.error)));
            }
        };
        if !self.active.turn.dispatch.is_terminal() && self.active.ready_for_write() {
            self.active = match self
                .active
                .observe(SendObservation::ProcessLost, self.command.now_millis)
                .await
            {
                Ok(active) => active,
                Err(write) => {
                    self.active = write.state;
                    return Err(failure(self, CloseError::Write(write.error)));
                }
            };
        }
        if !self.active.turn.dispatch.is_terminal() {
            let cancel =
                self.active
                    .cancel_intent()
                    .cloned()
                    .unwrap_or_else(|| crate::HostCancelIntent {
                        owner,
                        turn_id: self.active.turn.dispatch.turn_id().clone(),
                        client_intent_id: self.command.client_intent_id.clone(),
                        now_millis: self.command.now_millis,
                    });
            if !self.cancel_committed {
                self.active = match self.active.begin_cancel(&cancel).await {
                    Ok(active) => active,
                    Err(write) => {
                        self.active = write.state;
                        return Err(failure(self, CloseError::Write(write.error)));
                    }
                };
                self.cancel_committed = true;
            }
            if !self.cancel_dispatched && !self.cancel_delivery_ambiguous {
                self.active = match self.active.dispatch_cancel(&cancel).await {
                    Ok(active) => active,
                    Err(write) => {
                        let mut write = *write;
                        let _ = write.state.turn.driver.request_host_termination();
                        self.active = write.state;
                        self.cancel_delivery_ambiguous = true;
                        return Err(failure(self, CloseError::Write(write.error)));
                    }
                };
                self.cancel_dispatched = true;
            }
        }
        if self.active.turn.driver.teardown_cause().is_none()
            && let Err(error) = self.active.turn.driver.request_host_close()
        {
            return Err(failure(self, CloseError::Driver(error)));
        }
        Ok(ClosingProcessWrite {
            active: self.active,
            command: self.command,
        })
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ClosingProcessWrite<H, J> {
    pub async fn converge_zero(
        self,
        token: u64,
        now_millis: i64,
    ) -> Result<ZeroCloseState<H, J>, Box<CloseFailure<Self>>> {
        let Self {
            mut active,
            command,
        } = self;
        active = match active.accept_latest_durable_terminal() {
            Ok(active) => active,
            Err(write) => {
                let write = *write;
                return Err(failure(
                    Self {
                        active: write.state,
                        command,
                    },
                    CloseError::Write(write.error),
                ));
            }
        };
        if !active.turn.dispatch.is_terminal() {
            active = match active
                .observe(SendObservation::ProcessLost, now_millis)
                .await
            {
                Ok(active) => active,
                Err(write) => {
                    let write = *write;
                    return Err(failure(
                        Self {
                            active: write.state,
                            command,
                        },
                        CloseError::Write(write.error),
                    ));
                }
            };
        }
        let receipt = match WorkerZeroProof::new(active.turn.driver.runtime_owner().clone(), token)
        {
            Ok(receipt) => receipt,
            Err(error) => {
                return Err(failure(Self { active, command }, error));
            }
        };
        let handoff = match active.turn.driver.take_zero_process_handoff() {
            Ok(handoff) => handoff,
            Err(error) => {
                return Err(failure(Self { active, command }, CloseError::Driver(error)));
            }
        };
        let ZeroProcessHandoff { lease, proof, .. } = handoff;
        Ok(ZeroCloseState {
            active,
            lease,
            proof: Some(RetainedProof::Native(proof)),
            command,
            receipt,
        })
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ZeroCloseState<H, J> {
    pub fn receipt(&self) -> &WorkerZeroProof {
        &self.receipt
    }

    pub async fn finalize(
        mut self,
        command: &CloseSessionCommand,
        receipt: &WorkerZeroProof,
    ) -> Result<PreparedProcessWrite<H, J>, Box<CloseFailure<Self>>> {
        if command != &self.command || receipt != &self.receipt {
            return Err(failure(self, CloseError::Intent));
        }
        match RetainedProof::finalize(&mut self.proof, &mut self.lease, command).await {
            Ok(()) => Ok(self.active),
            Err(error) => Err(failure(self, error)),
        }
    }
}

pub(super) fn failure<S>(state: S, error: CloseError) -> Box<CloseFailure<S>> {
    Box::new(CloseFailure { state, error })
}
