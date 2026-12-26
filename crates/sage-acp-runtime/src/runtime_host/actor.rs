use std::{sync::Arc, time::Instant};

use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::ConfigIntent,
};
use sage_acp_store::{AdapterTurnCursor, SendObservation};

#[path = "actor_close.rs"]
mod actor_close;
#[path = "actor_park.rs"]
mod actor_park;
#[path = "actor_session_config.rs"]
mod actor_session_config;
#[path = "actor_steer.rs"]
mod actor_steer;

use super::{
    mailbox::{Envelope, HostMailbox, HostMessage},
    types::{
        HostCancelIntent, HostCloseIntent, HostCommand, HostError, HostOutcome, HostPromptIntent,
        HostReply, HostState, Pending, PendingOperation, PromptWrite, RuntimeEngine,
    },
};

pub(super) struct Actor<E> {
    pub(super) engine: E,
    pub(super) state: HostState,
    pub(super) owner: Option<RuntimeOwner>,
    pub(super) active_turn: Option<SageTurnId>,
    pub(super) pending_prompt: bool,
    pub(super) pending_cancel: Option<Pending<HostCancelIntent>>,
    pub(super) pending_terminal: Option<(RuntimeOwner, AdapterTurnCursor)>,
    pub(super) pending_close: Option<Pending<HostCloseIntent>>,
    pub(super) pending_config: Option<PendingOperation>,
    pub(super) queued_config: Option<ConfigIntent>,
    pub(super) pending_steer: Option<PendingOperation>,
    pub(super) last_operation: u64,
}

impl<E: RuntimeEngine> Actor<E> {
    pub(super) fn new(engine: E) -> Self {
        Self {
            engine,
            state: HostState::Cold,
            owner: None,
            active_turn: None,
            pending_prompt: false,
            pending_cancel: None,
            pending_terminal: None,
            pending_close: None,
            pending_config: None,
            queued_config: None,
            pending_steer: None,
            last_operation: 0,
        }
    }

    pub(super) fn run(mut self, mailbox: Arc<HostMailbox>) {
        while let Some(message) = mailbox.wait_next(
            [&self.pending_config, &self.pending_steer]
                .into_iter()
                .flatten()
                .map(|pending| pending.deadline)
                .min(),
        ) {
            match message {
                HostMessage::ConfigCompletion(completion) => self.complete_config(completion),
                HostMessage::SteerCompletion(completion) => self.complete_steer(completion),
                HostMessage::OperationDeadline => {
                    if expired(&self.pending_config) {
                        self.expire_pending_config();
                    }
                    self.expire_pending_steer();
                }
                HostMessage::Command(envelope) => {
                    if self.run_command(*envelope, &mailbox) {
                        break;
                    }
                }
            }
        }
        let stopped = self.state == HostState::Closed;
        self.fail_pending_config(HostError::Closed);
        self.settle_pending_steer(Err(HostError::Closed));
        if stopped {
            mailbox.close();
        } else {
            let _ = self
                .engine
                .shutdown(Instant::now() + sage_acp_core::close_budget());
        }
    }

    /// Whether this was the command that shut the host down.
    fn run_command(&mut self, envelope: Envelope, mailbox: &Arc<HostMailbox>) -> bool {
        let Envelope {
            command,
            reply,
            deadline,
        } = envelope;
        match command {
            HostCommand::ConfigureSession(_)
            | HostCommand::ConfigureNextTurn(_)
            | HostCommand::NativeRpc(_) => {
                self.begin_configure_session(command, reply, deadline, mailbox);
                return false;
            }
            HostCommand::Steer(intent) => {
                self.begin_steer(&intent, reply, deadline, mailbox);
                return false;
            }
            _ => {}
        }
        let stop = matches!(command, HostCommand::Shutdown);
        let ends_session = stop || matches!(command, HostCommand::BeginClose(_));
        let ends_steer = ends_session
            || matches!(
                command,
                HostCommand::Cancel(_) | HostCommand::Terminal { .. }
            );
        if ends_session || matches!(command, HostCommand::BeginPark) {
            self.queued_config = None;
            if self.pending_config.is_some() {
                self.engine.abandon_configuration(deadline);
                self.settle_pending_config(Err(HostError::Closed));
            }
        }
        let result = if Instant::now() >= deadline {
            Err(HostError::Deadline)
        } else {
            self.dispatch(command, deadline)
        };
        let stopped = stop && result.is_ok();
        if ends_steer && result.is_ok() {
            self.settle_pending_steer(Err(HostError::Intent));
        }
        let _ = reply.send(result);
        self.apply_queued_config(mailbox);
        stopped
    }

    fn dispatch(
        &mut self,
        command: HostCommand,
        deadline: Instant,
    ) -> Result<HostReply, HostError> {
        let outcome = match command {
            HostCommand::ConfigureSession(_)
            | HostCommand::ConfigureNextTurn(_)
            | HostCommand::NativeRpc(_)
            | HostCommand::Steer(_) => Err(HostError::State),
            HostCommand::State => return Ok(HostReply::State(self.state)),
            HostCommand::PreparePrompt(intent) => {
                return self.prepare_prompt(&intent).map(HostReply::Prepared);
            }
            HostCommand::ResolvePermission {
                owner,
                request_id,
                decision,
            } => self.resolve_permission(&owner, &request_id, decision),
            HostCommand::Activate(owner) => self.activate(owner),
            HostCommand::DispatchPrompt { owner, turn_id } => {
                self.dispatch_prompt(&owner, &turn_id)
            }
            HostCommand::Cancel(intent) => self.cancel(&intent),
            HostCommand::TurnStarted { owner, turn_id } => self.turn_started(&owner, turn_id),
            HostCommand::Terminal { owner, cursor } => self.terminal(owner, cursor),
            HostCommand::ProjectSwitched(_) => Ok(if self.state == HostState::Running {
                HostOutcome::BackgroundTurnContinues
            } else {
                HostOutcome::ProjectSwitchObserved
            }),
            HostCommand::BeginClose(intent) => self.begin_close(&intent),
            HostCommand::FinishClose(intent) => self.finish_close(&intent),
            HostCommand::RecoverClose(intent) => self.recover_close(&intent),
            HostCommand::AcceptDurableCompleted => self.accept_durable_completed(),
            HostCommand::BeginPark => self.engine.begin_park().map(|()| HostOutcome::Shutdown),
            HostCommand::FinishPark => self
                .engine
                .park_zero(deadline)
                .map(|()| HostOutcome::Shutdown),
            HostCommand::Shutdown => self.shutdown(deadline),
        };
        outcome.map(HostReply::Outcome)
    }

    fn activate(&mut self, owner: RuntimeOwner) -> Result<HostOutcome, HostError> {
        if self.state != HostState::Cold || owner.runtime_epoch == RuntimeEpoch::ZERO {
            return Err(HostError::State);
        }
        if let Err(error) = self.engine.activate(&owner) {
            if error != HostError::Unavailable {
                self.settle_failure(&error, HostState::Cold);
            }
            return Err(error);
        }
        self.owner = Some(owner);
        self.state = HostState::Idle;
        Ok(HostOutcome::Activated)
    }

    fn resolve_permission(
        &mut self,
        owner: &RuntimeOwner,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<HostOutcome, HostError> {
        admit(self.is_live(owner))?;
        self.engine
            .resolve_permission(owner, request_id, decision)?;
        Ok(HostOutcome::PermissionResolved)
    }

    fn prepare_prompt(&mut self, intent: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        admit(self.state == HostState::Idle && self.matches_owner(&intent.command.owner))?;
        let turn_id = self.engine.prepare_prompt(intent).inspect_err(|error| {
            if !error.refused_before_prepare() {
                self.state = HostState::Recovery;
            }
        })?;
        self.active_turn = Some(turn_id.clone());
        self.pending_prompt = true;
        self.state = HostState::Running;
        Ok(turn_id)
    }

    fn dispatch_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<HostOutcome, HostError> {
        admit(self.is_running(owner, turn_id))?;
        if !std::mem::take(&mut self.pending_prompt) {
            return Err(HostError::State);
        }
        self.deliver(owner, turn_id)
            .inspect_err(|_| self.state = HostState::Recovery)
    }

    fn deliver(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<HostOutcome, HostError> {
        let mut write = self.engine.dispatch_prompt(owner, turn_id)?;
        if write == PromptWrite::ZeroBytes {
            write = self.engine.retry_prompt(owner, turn_id)?;
        }
        let (observation, error) = match write {
            PromptWrite::Complete => return Ok(HostOutcome::PromptAccepted),
            PromptWrite::ZeroBytes => (SendObservation::ProcessLost, HostError::RetryExhausted),
            PromptWrite::PossibleBytes => {
                (SendObservation::PossibleBytes, HostError::DeliveryUnknown)
            }
        };
        self.engine.observe_send(owner, turn_id, observation)?;
        Err(error)
    }

    fn cancel(&mut self, intent: &HostCancelIntent) -> Result<HostOutcome, HostError> {
        let retried = self
            .pending_cancel
            .as_ref()
            .filter(|pending| self.state == HostState::Recovery && pending.intent == *intent)
            .map(|pending| pending.begun);
        match retried {
            Some(true) => return Err(HostError::RecoveryRequired),
            Some(false) => {}
            None => admit(self.is_running(&intent.owner, &intent.turn_id) && !self.pending_prompt)?,
        }
        if let Err(error) = self.engine.begin_cancel(intent) {
            let refused = self.settle_failure(&error, HostState::Running);
            self.pending_cancel = (!refused).then(|| Pending::new(intent, false));
            return Err(error);
        }
        self.pending_cancel = Some(Pending::new(intent, true));
        self.engine
            .dispatch_cancel(intent)
            .inspect_err(|_| self.state = HostState::Recovery)?;
        self.pending_cancel = None;
        self.state = HostState::Running;
        Ok(HostOutcome::CancelQueued)
    }

    fn turn_started(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: SageTurnId,
    ) -> Result<HostOutcome, HostError> {
        admit(self.state == HostState::Idle && self.matches_owner(owner))?;
        self.active_turn = Some(turn_id);
        self.state = HostState::Running;
        Ok(HostOutcome::TurnStarted)
    }

    fn terminal(
        &mut self,
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    ) -> Result<HostOutcome, HostError> {
        let retried = self.state == HostState::Recovery
            && self
                .pending_terminal
                .as_ref()
                .is_some_and(|(pending, held)| *pending == owner && *held == cursor);
        admit(
            retried
                || self.is_running(&owner, cursor.turn_id())
                    && cursor.state().is_terminal()
                    && !self.pending_prompt,
        )?;
        if let Err(error) = self.engine.accept_terminal(&cursor) {
            let refused = self.settle_failure(&error, HostState::Running);
            self.pending_terminal = (!refused).then_some((owner, cursor));
            return Err(error);
        }
        self.end_turn();
        Ok(HostOutcome::TurnTerminal)
    }

    pub(super) fn end_turn(&mut self) {
        self.active_turn = None;
        self.pending_cancel = None;
        self.pending_terminal = None;
        self.state = HostState::Idle;
    }

    pub(super) fn end_session(&mut self, state: HostState) {
        self.end_turn();
        self.owner = None;
        self.pending_prompt = false;
        self.pending_close = None;
        self.state = state;
    }

    /// Whether the engine refused before it did anything, so `before` still holds.
    pub(super) fn settle_failure(&mut self, error: &HostError, before: HostState) -> bool {
        let refused = matches!(error, HostError::Capacity | HostError::Intent);
        self.state = if refused { before } else { HostState::Recovery };
        refused
    }

    pub(super) fn next_operation(&mut self) -> u64 {
        self.last_operation += 1;
        self.last_operation
    }

    pub(super) fn matches_owner(&self, owner: &RuntimeOwner) -> bool {
        self.owner.as_ref() == Some(owner)
    }

    pub(super) fn is_live(&self, owner: &RuntimeOwner) -> bool {
        matches!(self.state, HostState::Idle | HostState::Running) && self.matches_owner(owner)
    }

    pub(super) fn is_running(&self, owner: &RuntimeOwner, turn_id: &SageTurnId) -> bool {
        self.state == HostState::Running
            && self.matches_owner(owner)
            && self.active_turn.as_ref() == Some(turn_id)
    }
}

pub(super) fn expired(pending: &Option<PendingOperation>) -> bool {
    pending
        .as_ref()
        .is_some_and(|pending| Instant::now() >= pending.deadline)
}

pub(super) fn admit(allowed: bool) -> Result<(), HostError> {
    allowed.then_some(()).ok_or(HostError::Intent)
}
