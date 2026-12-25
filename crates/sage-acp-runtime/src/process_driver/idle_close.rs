use super::close::RetainedProof;
use crate::{
    ActivatedSession, ActiveDispatch, CoordinatorActivationHandoff, IdleActivationParts,
    SessionTreeLease,
};
use crate::{ProcessTreeControl, StdinTransport};
use sage_acp_core::TreeExit;
use sage_acp_store::{CloseSessionCommand, FinalizeCloseCommand, SendObservation};

use super::{
    CompletedActivationDriverParts, HarnessProcess, PreparedActivationTurn, WorkerZeroProof,
    ZeroProofOf,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum IdleCloseError {
    #[error("the idle close command is stale or foreign")]
    Intent,
    #[error("the activation handoff is not ready for idle close")]
    Activation,
    #[error("the durable session close transition failed")]
    Session(#[from] crate::SessionCoordinatorError),
    #[error("the prepared Turn close transition failed")]
    Turn(#[from] crate::CoordinatorError),
    #[error("the process tree close transition failed")]
    Driver,
    #[error("the zero-process proof token is invalid or exhausted")]
    Proof,
}

pub(crate) struct IdleCloseFailure<S> {
    pub state: S,
    pub error: IdleCloseError,
}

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
    ) -> Result<IdleClosingState<H>, Box<IdleCloseFailure<Self>>> {
        let mut candidate = match self {
            Self::Candidate(candidate) => {
                if candidate.command != command {
                    return Err(failure(Self::Candidate(candidate), IdleCloseError::Intent));
                }
                candidate
            }
            source @ (Self::Activation(_) | Self::Prepared(_)) => {
                match candidate_from_source(source, command) {
                    Ok(candidate) => candidate,
                    Err(failure) => return Err(failure),
                }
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
            return Err(failure(Self::Candidate(candidate), IdleCloseError::Driver));
        }
        Ok(IdleClosingState { candidate })
    }
}

impl<H: HarnessProcess> IdleClosingState<H> {
    pub(crate) fn owner(&self) -> &sage_acp_protocol::scheduler::RuntimeOwner {
        self.candidate.lease.owner()
    }

    pub(crate) fn converge_zero(
        self,
        token: u64,
    ) -> Result<IdleZeroState<H>, Box<IdleCloseFailure<Self>>> {
        let receipt = match WorkerZeroProof::new(self.owner().clone(), token) {
            Ok(receipt) => receipt,
            Err(_) => return Err(failure(self, IdleCloseError::Proof)),
        };
        let proof = match self.candidate.control.wait_zero() {
            Ok((_exit, proof)) => proof,
            Err(_) => return Err(failure(self, IdleCloseError::Driver)),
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
    ) -> Result<(), Box<IdleCloseFailure<Self>>> {
        if command != &self.candidate.command || receipt != &self.receipt {
            return Err(failure(self, IdleCloseError::Intent));
        }
        let retained = match self.proof.take() {
            Some(proof) => proof,
            None => return Err(failure(self, IdleCloseError::Proof)),
        };
        let proof = match retained.validate(self.candidate.lease.owner()) {
            Ok(proof) => proof,
            Err((retained, _)) => {
                self.proof = Some(retained);
                return Err(failure(self, IdleCloseError::Driver));
            }
        };
        match self
            .candidate
            .lease
            .finalize_close_after_zero_process_retained(
                FinalizeCloseCommand {
                    request: command.clone(),
                },
                proof,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err((error, proof)) => {
                self.proof = Some(RetainedProof::Validated(proof));
                Err(failure(self, error.into()))
            }
        }
    }
}

fn candidate_from_source<H: HarnessProcess>(
    source: IdleCloseBeginState<H>,
    command: CloseSessionCommand,
) -> Result<IdleCloseCandidate<H>, Box<IdleCloseFailure<IdleCloseBeginState<H>>>> {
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
    if parts.owner.project_id != command.project_id
        || parts.owner.chat_id != command.chat_id
        || parts.owner.session_id != command.session_id
        || parts.owner.runtime_epoch != command.runtime_epoch
    {
        return Err(failure(
            rebuild_source(parts, dispatch, active_turn),
            IdleCloseError::Intent,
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
                IdleCloseError::Activation,
            ));
        }
    };
    if handoff != CoordinatorActivationHandoff::Ready {
        return Err(failure(
            IdleCloseBeginState::Candidate(IdleCloseCandidate {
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
            }),
            IdleCloseError::Activation,
        ));
    }
    Ok(IdleCloseCandidate {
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
    })
}

fn rebuild_source<H: HarnessProcess>(
    parts: CompletedActivationDriverParts<H>,
    dispatch: Option<ActiveDispatch>,
    active_turn: Option<sage_acp_core::ActiveTurnIntent>,
) -> IdleCloseBeginState<H>
where
{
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

fn failure<S>(state: S, error: IdleCloseError) -> Box<IdleCloseFailure<S>> {
    Box::new(IdleCloseFailure { state, error })
}
