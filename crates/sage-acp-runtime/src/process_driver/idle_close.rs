use super::close::{RetainedProof, failure};
use crate::{
    ActivatedSession, ActiveDispatch, CoordinatorActivationHandoff, IdleActivationParts,
    SessionTreeLease,
};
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
    pub(crate) fn activation(parts: CompletedActivationDriverParts<H>) -> Self {
        Self::Activation(parts)
    }

    pub(crate) fn prepared(turn: PreparedActivationTurn<H>) -> Self {
        Self::Prepared(turn)
    }

    pub(crate) async fn begin(
        self,
        command: CloseSessionCommand,
    ) -> Result<IdleClosingState<H>, Box<CloseFailure<Self>>> {
        let mut candidate = match self {
            Self::Candidate(candidate) => {
                if candidate.command != command {
                    return Err(failure(Self::Candidate(candidate), CloseError::Intent));
                }
                candidate
            }
            source @ (Self::Activation(_) | Self::Prepared(_)) => {
                candidate_from_source(source, command)?
            }
        };
        if !candidate.close_committed {
            if let Err(error) = candidate
                .lease
                .close_session(candidate.command.clone())
                .await
            {
                return Err(failure(Self::Candidate(candidate), error.into()));
            }
            candidate.close_committed = true;
        }
        if let Some(dispatch) = candidate.dispatch.as_mut() {
            if dispatch.projection_retry_pending()
                && let Err(error) = dispatch.retry_projection()
            {
                return Err(failure(Self::Candidate(candidate), error.into()));
            }
            if !dispatch.is_terminal()
                && let Err(error) = dispatch
                    .observe(
                        SendObservation::ProcessLost,
                        None,
                        candidate.command.now_millis,
                    )
                    .await
            {
                return Err(failure(Self::Candidate(candidate), error.into()));
            }
        }
        if !candidate.stdin_closed {
            candidate.transport.close();
            candidate.stdin_closed = true;
        }
        if candidate
            .control
            .request_graceful_termination(TreeExit::Cancelled)
            .is_err()
        {
            return Err(failure(
                Self::Candidate(candidate),
                CloseError::Driver(DriverError::Tree),
            ));
        }
        Ok(IdleClosingState { candidate })
    }
}

impl<H: HarnessProcess> IdleClosingState<H> {
    pub(crate) fn converge_zero(
        self,
        token: u64,
    ) -> Result<IdleZeroState<H>, Box<CloseFailure<Self>>> {
        let receipt = match WorkerZeroProof::new(self.candidate.lease.owner().clone(), token) {
            Ok(receipt) => receipt,
            Err(error) => return Err(failure(self, error)),
        };
        let proof = match self.candidate.control.wait_zero() {
            Ok((_exit, proof)) => proof,
            Err(_) => return Err(failure(self, CloseError::Driver(DriverError::Tree))),
        };
        Ok(IdleZeroState {
            candidate: self.candidate,
            proof: Some(RetainedProof::Native(proof)),
            receipt,
        })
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

fn candidate_from_source<H: HarnessProcess>(
    source: IdleCloseBeginState<H>,
    command: CloseSessionCommand,
) -> Result<IdleCloseCandidate<H>, Box<CloseFailure<IdleCloseBeginState<H>>>> {
    let (parts, dispatch, active_turn) = match source {
        IdleCloseBeginState::Activation(parts) => (parts, None, None),
        IdleCloseBeginState::Prepared(prepared) => {
            let PreparedActivationTurn {
                parts,
                dispatch,
                active_turn,
            } = prepared;
            (parts, Some(dispatch), Some(active_turn))
        }
        IdleCloseBeginState::Candidate(candidate) => return Ok(candidate),
    };
    if !command.is_for(&parts.owner) {
        return Err(failure(
            rebuild_source(parts, dispatch, active_turn),
            CloseError::Intent,
        ));
    }
    let CompletedActivationDriverParts {
        parts,
        idle_decoder,
        transport,
        control,
        owner,
        clock,
    } = parts;
    let (adapter, journal, resources, session) = parts.into_parts();
    let (lease, handoff) = match journal.into_handoff() {
        Ok(value) => value,
        Err(journal) => {
            let parts = CompletedActivationDriverParts {
                parts: IdleActivationParts::new(adapter, *journal, resources, session),
                idle_decoder,
                transport,
                control,
                owner,
                clock,
            };
            return Err(failure(
                rebuild_source(parts, dispatch, active_turn),
                CloseError::Activation,
            ));
        }
    };
    let candidate = IdleCloseCandidate {
        _adapter: adapter,
        _resources: resources,
        _session: session,
        transport,
        control,
        lease,
        dispatch,
        command,
        close_committed: false,
        stdin_closed: false,
    };
    if handoff != CoordinatorActivationHandoff::Ready {
        return Err(failure(
            IdleCloseBeginState::Candidate(candidate),
            CloseError::Activation,
        ));
    }
    Ok(candidate)
}

fn rebuild_source<H: HarnessProcess>(
    parts: CompletedActivationDriverParts<H>,
    dispatch: Option<ActiveDispatch>,
    active_turn: Option<sage_acp_core::ActiveTurnIntent>,
) -> IdleCloseBeginState<H> {
    match (dispatch, active_turn) {
        (Some(dispatch), Some(active_turn)) => {
            IdleCloseBeginState::Prepared(PreparedActivationTurn {
                parts,
                dispatch,
                active_turn,
            })
        }
        _ => IdleCloseBeginState::Activation(parts),
    }
}
