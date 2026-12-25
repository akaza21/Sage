use super::close::{RetainedProof, failure, prove_zero};
use crate::{ActivatedSession, ActiveDispatch, CoordinatorActivationHandoff, SessionTreeLease};
use crate::{ProcessTreeControl, StdinTransport};
use sage_acp_core::TreeExit;
use sage_acp_store::{CloseSessionCommand, SendObservation};

use super::{
    CloseError, CloseFailure, CompletedActivationDriverParts, DriverError, HarnessProcess,
    PreparedActivationTurn, WorkerZeroProof, ZeroProofOf,
};

#[expect(
    clippy::large_enum_variant,
    reason = "transient idle-close handoff enum; ReplyLane adds ~96B to PreparedActivationTurn"
)]
pub(crate) enum IdleCloseBeginState<H: HarnessProcess> {
    Activation(CompletedActivationDriverParts<H>),
    Prepared(PreparedActivationTurn<H>),
    Candidate(IdleCloseCandidate<H>),
}

pub(crate) struct IdleCloseCandidate<H: HarnessProcess> {
    _adapter: H::Adapter,
    _resources: H::Resources,
    _session: ActivatedSession,
    transport: H::Input,
    control: H::Tree,
    lease: SessionTreeLease,
    dispatch: Option<ActiveDispatch>,
    command: CloseSessionCommand,
    close_committed: bool,
    stdin_closed: bool,
}

pub(crate) struct IdleClosingState<H: HarnessProcess> {
    candidate: IdleCloseCandidate<H>,
}

pub(crate) struct IdleZeroState<H: HarnessProcess> {
    candidate: IdleCloseCandidate<H>,
    proof: Option<RetainedProof<ZeroProofOf<H>>>,
    receipt: WorkerZeroProof,
}

impl<H: HarnessProcess> IdleCloseBeginState<H> {
    pub(crate) async fn begin(
        self,
        command: CloseSessionCommand,
    ) -> Result<IdleClosingState<H>, Box<CloseFailure<Self>>> {
        let mut candidate = self.into_candidate(command)?;
        match candidate.end_session().await {
            Ok(()) => Ok(IdleClosingState { candidate }),
            Err(error) => Err(failure(Self::Candidate(candidate), error)),
        }
    }

    fn into_candidate(
        self,
        command: CloseSessionCommand,
    ) -> Result<IdleCloseCandidate<H>, Box<CloseFailure<Self>>> {
        let parts = match &self {
            Self::Candidate(candidate) if candidate.command != command => {
                return Err(failure(self, CloseError::Intent));
            }
            Self::Candidate(_) => None,
            Self::Activation(parts) => Some(parts),
            Self::Prepared(turn) => Some(&turn.parts),
        };
        if parts.is_some_and(|parts| parts.owner != command.owner) {
            return Err(failure(self, CloseError::Intent));
        }
        let handoff = match parts.map(|parts| parts.parts.journal().handoff()) {
            Some(None) => return Err(failure(self, CloseError::Activation)),
            handoff => handoff.flatten(),
        };
        let (parts, dispatch) = match self {
            Self::Candidate(candidate) => return Ok(candidate),
            Self::Activation(parts) => (parts, None),
            Self::Prepared(turn) => (turn.parts, Some(turn.dispatch)),
        };
        let (adapter, journal, resources, session) = parts.parts.into_parts();
        let candidate = IdleCloseCandidate {
            _adapter: adapter,
            _resources: resources,
            _session: session,
            transport: parts.transport,
            control: parts.control,
            lease: journal.into_lease(),
            dispatch,
            command,
            close_committed: false,
            stdin_closed: false,
        };
        if handoff != Some(CoordinatorActivationHandoff::Ready) {
            return Err(failure(Self::Candidate(candidate), CloseError::Activation));
        }
        Ok(candidate)
    }
}

impl<H: HarnessProcess> IdleCloseCandidate<H> {
    async fn end_session(&mut self) -> Result<(), CloseError> {
        if !self.close_committed {
            self.lease.close_session(self.command.clone()).await?;
            self.close_committed = true;
        }
        if let Some(dispatch) = self.dispatch.as_mut() {
            if dispatch.projection_retry_pending() {
                dispatch.retry_projection()?;
            }
            if !dispatch.is_terminal() {
                dispatch
                    .observe(SendObservation::ProcessLost, None, self.command.now_millis)
                    .await?;
            }
        }
        if !self.stdin_closed {
            self.transport.close();
            self.stdin_closed = true;
        }
        self.control
            .request_graceful_termination(TreeExit::Cancelled)
            .map_err(|_| DriverError::Tree.into())
    }
}

impl<H: HarnessProcess> IdleClosingState<H> {
    pub(crate) fn converge_zero(
        self,
        token: u64,
    ) -> Result<IdleZeroState<H>, Box<CloseFailure<Self>>> {
        let candidate = &self.candidate;
        match prove_zero(candidate.lease.owner(), &candidate.control, token) {
            Ok((receipt, proof)) => Ok(IdleZeroState {
                candidate: self.candidate,
                proof: Some(proof),
                receipt,
            }),
            Err(error) => Err(failure(self, error)),
        }
    }
}

impl<H: HarnessProcess> IdleZeroState<H> {
    pub(crate) fn receipt(&self) -> &WorkerZeroProof {
        &self.receipt
    }

    pub(crate) async fn finalize(
        mut self,
        command: &CloseSessionCommand,
        receipt: &WorkerZeroProof,
    ) -> Result<(), Box<CloseFailure<Self>>> {
        if command != &self.candidate.command || receipt != &self.receipt {
            return Err(failure(self, CloseError::Intent));
        }
        match RetainedProof::finalize(&mut self.proof, &mut self.candidate.lease, command).await {
            Ok(()) => Ok(()),
            Err(error) => Err(failure(self, error)),
        }
    }
}
