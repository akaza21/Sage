use crate::CoordinatorZeroToken;
use crate::SqliteAdapterBatchJournal;
use crate::{
    AdapterBatchJournal, ProcessTreeControl, SessionCoordinatorError, SessionTreeLease,
    ZeroProcessProof,
};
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
            .id_bytes()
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
    Write(#[from] PreparedWriteError),
    #[error("the process tree close transition failed")]
    Driver(DriverError),
    #[error("the zero-process proof token is invalid or exhausted")]
    Proof,
}

impl From<DriverError> for CloseError {
    fn from(error: DriverError) -> Self {
        Self::Driver(error)
    }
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

type ZeroProcess<H> = (
    WorkerZeroProof,
    ZeroProcessHandoff<SessionTreeLease, ZeroProofOf<H>>,
);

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
            active.mark_durable_mutation_unknown();
        }
        Self {
            active,
            command,
            close_committed: false,
            cancel_committed,
            cancel_dispatched,
            cancel_delivery_ambiguous,
            authoritative_projection: None,
        }
    }

    pub(crate) fn command(&self) -> &CloseSessionCommand {
        &self.command
    }

    pub async fn begin(mut self) -> Result<ClosingProcessWrite<H, J>, Box<CloseFailure<Self>>> {
        match self.stop_turn().await {
            Ok(()) => Ok(ClosingProcessWrite {
                active: self.active,
                command: self.command,
            }),
            Err(error) => Err(failure(self, error)),
        }
    }

    async fn stop_turn(&mut self) -> Result<(), CloseError> {
        let active = &mut self.active;
        let now_millis = self.command.now_millis;
        if self.command.owner != *active.turn.driver.runtime_owner() {
            return Err(CloseError::Intent);
        }
        if active.durable_mutation_unknown() {
            let mutation = active
                .reconcile_durable_mutation_unknown(now_millis)
                .await?;
            self.authoritative_projection = Some(mutation.projection_revision);
        }
        if !self.close_committed {
            let mut durable_command = self.command.clone();
            if let Some(projection) = self.authoritative_projection {
                durable_command.expected_projection_revision = projection;
            }
            let lease = active.turn.driver.lease.as_mut().ok_or(DriverError::Tree)?;
            lease.close_session(durable_command).await?;
            self.close_committed = true;
        }
        active.accept_latest_durable_terminal()?;
        if !active.turn.dispatch.is_terminal() && active.ready_for_write() {
            active
                .observe(SendObservation::ProcessLost, now_millis)
                .await?;
        }
        if !active.turn.dispatch.is_terminal() {
            let cancel =
                active
                    .cancel_intent()
                    .cloned()
                    .unwrap_or_else(|| crate::HostCancelIntent {
                        owner: self.command.owner.clone(),
                        turn_id: active.turn.dispatch.turn_id().clone(),
                        client_intent_id: self.command.client_intent_id.clone(),
                        now_millis,
                    });
            if !self.cancel_committed {
                active.begin_cancel(&cancel).await?;
                self.cancel_committed = true;
            }
            if !self.cancel_dispatched && !self.cancel_delivery_ambiguous {
                if let Err(error) = active.dispatch_cancel(&cancel).await {
                    let _ = active.turn.driver.request_host_termination();
                    self.cancel_delivery_ambiguous = true;
                    return Err(error.into());
                }
                self.cancel_dispatched = true;
            }
        }
        if active.turn.driver.teardown_cause().is_none() {
            active.turn.driver.request_host_close()?;
        }
        Ok(())
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ClosingProcessWrite<H, J> {
    pub async fn converge_zero(
        mut self,
        token: u64,
        now_millis: i64,
    ) -> Result<ZeroCloseState<H, J>, Box<CloseFailure<Self>>> {
        match self.take_zero_process(token, now_millis).await {
            Ok((receipt, handoff)) => Ok(ZeroCloseState {
                active: self.active,
                lease: handoff.lease,
                proof: Some(RetainedProof::Native(handoff.proof)),
                command: self.command,
                receipt,
            }),
            Err(error) => Err(failure(self, error)),
        }
    }

    async fn take_zero_process(
        &mut self,
        token: u64,
        now_millis: i64,
    ) -> Result<ZeroProcess<H>, CloseError> {
        let active = &mut self.active;
        active.accept_latest_durable_terminal()?;
        if !active.turn.dispatch.is_terminal() {
            active
                .observe(SendObservation::ProcessLost, now_millis)
                .await?;
        }
        let driver = &mut active.turn.driver;
        let receipt = WorkerZeroProof::new(driver.runtime_owner().clone(), token)?;
        Ok((receipt, driver.take_zero_process_handoff()?))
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

pub(super) fn prove_zero<Tree: ProcessTreeControl>(
    owner: &RuntimeOwner,
    control: &Tree,
    token: u64,
) -> Result<(WorkerZeroProof, RetainedProof<Tree::ZeroProof>), CloseError> {
    let receipt = WorkerZeroProof::new(owner.clone(), token)?;
    let (_exit, proof) = control.wait_zero().map_err(|_| DriverError::Tree)?;
    Ok((receipt, RetainedProof::Native(proof)))
}
