use sage_acp_core::TreeExit;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{CloseSessionCommand, FinalizeCloseCommand, SendObservation};

use super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, HarnessProcess, PreparedProcessWrite,
    PreparedWriteError, WorkerCommand, WorkerEnvelope, WorkerReply, WorkerZeroProof,
    worker_command::WorkerResponder,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};
use crate::{
    ActiveDispatch, CoordinatorError, CoordinatorZeroToken, HostCancelIntent, HostError,
    ProcessTreeControl, SessionCoordinatorError, SessionTreeLease, StdinTransport,
    ZeroProcessProof,
};

#[derive(Debug, thiserror::Error)]
enum CloseError {
    #[error("the close command is stale or foreign")]
    Intent,
    #[error("the session close transition failed: {0}")]
    Session(#[from] SessionCoordinatorError),
    #[error("the activation handoff is not ready for close")]
    Activation,
    #[error("the prepared Turn close transition failed: {0}")]
    Turn(#[from] CoordinatorError),
    #[error("the active Turn close transition failed: {0}")]
    Write(#[from] PreparedWriteError),
    #[error("the process tree close transition failed")]
    Tree,
}

pub(super) enum EndingSession<H: HarnessProcess> {
    Idle(
        Box<CompletedActivationDriverParts<H>>,
        Option<ActiveDispatch>,
    ),
    Active(Box<PreparedProcessWrite<H>>),
    Reusable(Box<CompletedDriverParts<H>>),
}

enum ClosingStep {
    Begin,
    Draining,
    Zero {
        receipt: WorkerZeroProof,
        proof: ZeroProcessProof,
    },
}

/// A session on its way to being closed, or put aside when it has no command.
/// A step that failed can be asked for again.
pub(crate) struct ClosingSession<H: HarnessProcess> {
    session: EndingSession<H>,
    command: Option<CloseSessionCommand>,
    unsaved: Option<CloseSessionCommand>,
    stdin_closed: bool,
    step: ClosingStep,
}

pub(super) async fn begin<H: HarnessProcess>(
    session: EndingSession<H>,
    command: Option<CloseSessionCommand>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    let mut closing = Box::new(ClosingSession {
        session,
        unsaved: command.clone(),
        command,
        stdin_closed: false,
        step: ClosingStep::Begin,
    });
    let begun = closing.begin().await;
    closing.settle(begun.map(|()| WorkerReply::Unit), responder)
}

impl<H: HarnessProcess> ClosingSession<H> {
    pub(super) async fn handle<Auth>(
        mut self: Box<Self>,
        context: &FirstTurnWorkerContext<Auth>,
        envelope: WorkerEnvelope,
    ) -> FirstTurnWorkerState<H> {
        let (command, responder) = envelope.into_parts();
        let ended = match (&self.step, command) {
            (ClosingStep::Begin, WorkerCommand::BeginClose(command))
                if self.command.as_ref() == Some(&command) =>
            {
                let begun = self.begin().await;
                return self.settle(begun.map(|()| WorkerReply::Unit), responder);
            }
            (ClosingStep::Begin, _) => {
                responder.respond(Err(HostError::RecoveryRequired));
                return FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Closing(self));
            }
            (ClosingStep::Draining, WorkerCommand::WaitZero { owner })
                if owner == context.owner =>
            {
                let Some(receipt) = context.next_zero_proof() else {
                    return self.refuse(HostError::RecoveryRequired, responder);
                };
                let zero = self
                    .prove_zero(receipt.clone(), context.clock.now_millis())
                    .await;
                return self.settle(zero.map(|()| WorkerReply::Zero(receipt)), responder);
            }
            (ClosingStep::Zero { .. }, WorkerCommand::FinalizeClose { command, proof }) => {
                self.finalize(command, &proof).await
            }
            (ClosingStep::Zero { .. }, WorkerCommand::ParkAfterZero { owner })
                if owner == context.owner && matches!(self.session, EndingSession::Reusable(_)) =>
            {
                self.park().await
            }
            (ClosingStep::Draining, WorkerCommand::WaitZero { .. }) => {
                return self.refuse(HostError::Intent, responder);
            }
            _ => return self.refuse(HostError::State, responder),
        };
        match ended {
            Ok(()) => {
                drop(self);
                responder.respond(Ok(WorkerReply::Unit));
                FirstTurnWorkerState::Closed
            }
            Err(error) => self.settle(Err(error), responder),
        }
    }

    fn refuse(
        self: Box<Self>,
        error: HostError,
        responder: WorkerResponder,
    ) -> FirstTurnWorkerState<H> {
        responder.respond(Err(error));
        FirstTurnWorkerState::Closing(self)
    }

    fn settle(
        self: Box<Self>,
        result: Result<WorkerReply, CloseError>,
        responder: WorkerResponder,
    ) -> FirstTurnWorkerState<H> {
        match result {
            Ok(reply) => {
                responder.respond(Ok(reply));
                FirstTurnWorkerState::Closing(self)
            }
            Err(error) => {
                tracing::warn!(%error, "ACP worker could not finish a step of closing a session");
                responder.respond(Err(match error {
                    CloseError::Intent => HostError::Intent,
                    _ => HostError::RecoveryRequired,
                }));
                FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Closing(self))
            }
        }
    }

    async fn begin(&mut self) -> Result<(), CloseError> {
        if let (EndingSession::Active(active), Some(command)) = (&mut self.session, &self.command)
            && active.durable_mutation_unknown()
        {
            let mutation = active
                .reconcile_durable_mutation_unknown(command.now_millis)
                .await?;
            if let Some(unsaved) = &mut self.unsaved {
                unsaved.expected_projection_revision = mutation.projection_revision;
            }
        }
        if let Some(command) = &self.unsaved {
            self.session.lease()?.close_session(command.clone()).await?;
            self.unsaved = None;
        }
        match (&mut self.session, &self.command) {
            (EndingSession::Active(active), Some(command)) => stop_turn(active, command).await?,
            (EndingSession::Idle(parts, dispatch), Some(command)) => {
                if let Some(dispatch) = dispatch {
                    if dispatch.projection_retry_pending() {
                        dispatch.retry_projection()?;
                    }
                    if !dispatch.is_terminal() {
                        dispatch
                            .observe(SendObservation::ProcessLost, None, command.now_millis)
                            .await?;
                    }
                }
                parts.transport.close();
                stop_process(&parts.control)?;
            }
            (EndingSession::Reusable(parts), _) => {
                if !self.stdin_closed {
                    parts.write_close_session();
                    parts.close_stdin();
                    self.stdin_closed = true;
                }
                stop_process(&parts.control)?;
            }
            _ => return Err(CloseError::Intent),
        }
        self.step = ClosingStep::Draining;
        Ok(())
    }

    async fn prove_zero(
        &mut self,
        receipt: WorkerZeroProof,
        now_millis: i64,
    ) -> Result<(), CloseError> {
        let control = match &mut self.session {
            EndingSession::Active(active) => {
                active.accept_latest_durable_terminal()?;
                if !active.has_durable_terminal() {
                    active
                        .observe(SendObservation::ProcessLost, now_millis)
                        .await?;
                }
                &active.turn.driver.control
            }
            EndingSession::Idle(parts, _) => &parts.control,
            EndingSession::Reusable(parts) => &parts.control,
        };
        let (_exit, token) = control.wait_zero().map_err(|_| CloseError::Tree)?;
        let proof = token.coordinator_proof(self.session.lease()?.owner().clone())?;
        self.step = ClosingStep::Zero { receipt, proof };
        Ok(())
    }

    async fn finalize(
        &mut self,
        command: CloseSessionCommand,
        asked: &WorkerZeroProof,
    ) -> Result<(), CloseError> {
        let ClosingStep::Zero { receipt, proof } = &self.step else {
            return Err(CloseError::Intent);
        };
        if self.command.as_ref() != Some(&command) || asked != receipt {
            return Err(CloseError::Intent);
        }
        self.session
            .lease()?
            .finalize_close_after_zero_process(FinalizeCloseCommand { request: command }, proof)
            .await?;
        Ok(())
    }

    async fn park(&mut self) -> Result<(), CloseError> {
        let ClosingStep::Zero { proof, .. } = &self.step else {
            return Err(CloseError::Intent);
        };
        if self.session.terminal_state() != Some(TurnState::Completed) {
            return Err(CloseError::Intent);
        }
        self.session.lease()?.park_after_shutdown(proof).await?;
        Ok(())
    }

    pub(super) fn terminal_state(&self) -> Option<TurnState> {
        self.session.terminal_state()
    }

    pub(super) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        if let EndingSession::Reusable(parts) = &mut self.session {
            parts.park_after_zero(token).await;
        }
    }
}

impl<H: HarnessProcess> EndingSession<H> {
    fn lease(&mut self) -> Result<&mut SessionTreeLease, CloseError> {
        match self {
            Self::Idle(parts, _) => {
                let journal = parts.parts.journal_mut();
                journal.ready_lease().ok_or(CloseError::Activation)
            }
            Self::Active(active) => active.turn.driver.lease.as_mut().ok_or(CloseError::Tree),
            Self::Reusable(parts) => parts.lease.as_mut().ok_or(CloseError::Tree),
        }
    }

    fn terminal_state(&self) -> Option<TurnState> {
        match self {
            Self::Reusable(parts) => Some(parts.terminal_cursor().state()),
            Self::Idle(..) | Self::Active(_) => None,
        }
    }
}

fn stop_process(control: &impl ProcessTreeControl) -> Result<(), CloseError> {
    control
        .request_graceful_termination(TreeExit::Cancelled, sage_acp_core::EXIT_GRACE)
        .map_err(|_| CloseError::Tree)
}

async fn stop_turn<H: HarnessProcess>(
    active: &mut PreparedProcessWrite<H>,
    command: &CloseSessionCommand,
) -> Result<(), CloseError> {
    active.accept_latest_durable_terminal()?;
    if !active.has_durable_terminal() && active.ready_for_write() {
        active
            .observe(SendObservation::ProcessLost, command.now_millis)
            .await?;
    }
    if !active.has_durable_terminal() {
        let cancel = active
            .cancel_intent()
            .cloned()
            .unwrap_or_else(|| HostCancelIntent {
                owner: command.owner.clone(),
                turn_id: active.turn.dispatch.turn_id().clone(),
                client_intent_id: command.client_intent_id.clone(),
                now_millis: command.now_millis,
            });
        active.begin_cancel(&cancel).await?;
        if let Err(error) = active.dispatch_cancel(&cancel).await {
            active.give_up_cancel();
            return Err(error.into());
        }
    }
    if active.turn.driver.teardown_cause().is_none() {
        active
            .turn
            .driver
            .request_host_close()
            .map_err(|_| CloseError::Tree)?;
    }
    Ok(())
}
