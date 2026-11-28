use std::{sync::Arc, time::Instant};

use crate::acp::store::AdapterTurnCursor;
use sage_acp_protocol::scheduler::RuntimeOwner;

#[path = "actor_close.rs"]
mod actor_close;
#[path = "actor_harness.rs"]
mod actor_harness;
#[path = "actor_park.rs"]
mod actor_park;
#[path = "actor_session_config.rs"]
mod actor_session_config;
#[path = "actor_steer.rs"]
mod actor_steer;

use super::{
    mailbox::{HostMailbox, HostMessage},
    types::{
        CancelPhase, HostCancelIntent, HostCommand, HostError, HostOutcome, HostPromptIntent,
        HostReply, HostState, PendingCancel, PendingClose, PendingHostConfig, PendingHostSteer,
        PendingTerminal, PromptWrite, RuntimeEngine,
    },
};

pub(super) struct Actor<E> {
    pub(super) engine: E,
    pub(super) state: HostState,
    pub(super) owner: Option<RuntimeOwner>,
    pub(super) active_turn: Option<sage_acp_protocol::contract::SageTurnId>,
    pub(super) pending_prompt: bool,
    pub(super) pending_cancel: Option<PendingCancel>,
    pub(super) pending_terminal: Option<PendingTerminal>,
    pub(super) pending_close: Option<PendingClose>,
    pub(super) pending_config: Option<PendingHostConfig>,
    pub(super) queued_config: Option<sage_acp_protocol::session_config::ConfigIntent>,
    pub(super) next_config_operation: u64,
    pub(super) pending_steer: Option<PendingHostSteer>,
    pub(super) next_steer_operation: u64,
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
            next_config_operation: 0,
            pending_steer: None,
            next_steer_operation: 0,
        }
    }

    pub(super) fn run(mut self, mailbox: Arc<HostMailbox>) {
        while let Some(message) = mailbox.wait_next(
            [
                self.pending_config.as_ref().map(|pending| pending.deadline),
                self.pending_steer.as_ref().map(|pending| pending.deadline),
            ]
            .into_iter()
            .flatten()
            .min(),
        ) {
            match message {
                HostMessage::ConfigCompletion(completion) => {
                    self.complete_config(completion);
                }
                HostMessage::NativeRpcCompletion(completion) => {
                    self.complete_native_rpc(completion);
                }
                HostMessage::SteerCompletion(completion) => self.complete_steer(completion),
                HostMessage::OperationDeadline => {
                    if self
                        .pending_config
                        .as_ref()
                        .is_some_and(|pending| Instant::now() >= pending.deadline)
                    {
                        self.expire_pending_config();
                    }
                    if self
                        .pending_steer
                        .as_ref()
                        .is_some_and(|pending| Instant::now() >= pending.deadline)
                    {
                        self.settle_pending_steer(HostError::SteerOutcomeUnknown);
                    }
                }
                HostMessage::Command(envelope) => {
                    if matches!(
                        envelope.command,
                        HostCommand::ConfigureSession(_)
                            | HostCommand::ConfigureNextTurn(_)
                            | HostCommand::NativeRpc(_)
                    ) {
                        self.begin_configure_session(envelope, &mailbox);
                        continue;
                    }
                    if matches!(envelope.command, HostCommand::Steer(_)) {
                        self.begin_steer(envelope, &mailbox);
                        continue;
                    }
                    let stop = matches!(&envelope.command, HostCommand::Shutdown);
                    let ends_steer = matches!(
                        &envelope.command,
                        HostCommand::Cancel(_)
                            | HostCommand::Terminal { .. }
                            | HostCommand::BeginClose(_)
                            | HostCommand::Shutdown
                    );
                    let abandons_config = matches!(
                        &envelope.command,
                        HostCommand::BeginClose(_) | HostCommand::BeginPark | HostCommand::Shutdown
                    );
                    self.queued_config.take_if(|_| abandons_config);
                    if abandons_config && self.pending_config.is_some() {
                        self.engine.abandon_configuration(envelope.deadline);
                        self.settle_pending_config(HostError::Closed);
                    }
                    // Defense in depth: mailbox dequeue and actor dispatch are
                    // separate scheduling points, so queued expiry must be checked at
                    // both boundaries using the caller's original absolute deadline.
                    let result = if Instant::now() >= envelope.deadline {
                        Err(HostError::Deadline)
                    } else {
                        self.dispatch(envelope.command, envelope.deadline)
                    };
                    let stopped =
                        stop && matches!(result, Ok(HostReply::Outcome(HostOutcome::Shutdown)));
                    if ends_steer && result.is_ok() {
                        self.settle_pending_steer(HostError::Intent);
                    }
                    let _ = envelope.reply.send(result);
                    self.apply_queued_config(&mailbox);
                    if stopped {
                        self.fail_pending_config(HostError::Closed);
                        self.settle_pending_steer(HostError::Closed);
                        mailbox.close();
                        return;
                    }
                }
            }
        }
        self.fail_pending_config(HostError::Closed);
        self.settle_pending_steer(HostError::Closed);
        // Engine ownership must never be leaked: dropping the process driver
        // retains the platform supervisor's bounded emergency teardown path.
        let _ = self
            .engine
            .shutdown(Instant::now() + crate::acp::process::graceful_exit::close_budget());
    }

    fn dispatch(
        &mut self,
        command: HostCommand,
        deadline: Instant,
    ) -> Result<HostReply, HostError> {
        match command {
            HostCommand::ConfigureSession(_)
            | HostCommand::ConfigureNextTurn(_)
            | HostCommand::NativeRpc(_) => Err(HostError::State),
            HostCommand::ResolvePermission {
                owner,
                request_id,
                decision,
            } => self.resolve_permission(owner, request_id, decision),
            HostCommand::Activate(owner) => self.activate(owner),
            HostCommand::PreparePrompt(intent) => self.prepare_prompt(intent),
            HostCommand::DispatchPrompt { owner, turn_id } => self.dispatch_prompt(owner, turn_id),
            HostCommand::Steer(intent) => self.steer(intent),
            HostCommand::Cancel(intent) => self.cancel(intent),
            HostCommand::TurnStarted { owner, turn_id } => self.turn_started(owner, turn_id),
            HostCommand::Terminal { owner, cursor } => self.terminal(owner, cursor),
            HostCommand::ProjectSwitched(_) => {
                Ok(HostReply::Outcome(if self.state == HostState::Running {
                    HostOutcome::BackgroundTurnContinues
                } else {
                    HostOutcome::ProjectSwitchObserved
                }))
            }
            HostCommand::State => Ok(HostReply::State(self.state)),
            HostCommand::BeginClose(intent) => self.begin_close(intent),
            HostCommand::FinishClose(intent) => self.finish_close(intent),
            HostCommand::RecoverClose(intent) => self.recover_close(intent),
            HostCommand::AcceptDurableCompleted => self.accept_durable_completed(),
            HostCommand::BeginPark => self.begin_park(),
            HostCommand::FinishPark => self.finish_park(deadline),
            HostCommand::Shutdown => self.shutdown(deadline),
        }
    }

    fn activate(&mut self, owner: RuntimeOwner) -> Result<HostReply, HostError> {
        if self.state != HostState::Cold
            || owner.runtime_epoch == sage_acp_protocol::contract::RuntimeEpoch::ZERO
        {
            return Err(HostError::State);
        }
        self.state = HostState::Activating;
        match self.engine.activate(&owner) {
            Ok(()) => {
                self.owner = Some(owner);
                self.state = HostState::Idle;
                Ok(HostReply::Outcome(HostOutcome::Activated))
            }
            Err(error) => {
                self.state = if matches!(
                    error,
                    HostError::Unavailable | HostError::Intent | HostError::Capacity
                ) {
                    HostState::Cold
                } else {
                    HostState::Recovery
                };
                Err(error)
            }
        }
    }

    fn resolve_permission(
        &mut self,
        owner: RuntimeOwner,
        request_id: sage_acp_protocol::contract::SageServerRequestId,
        decision: sage_acp_protocol::permissions::PermissionDecision,
    ) -> Result<HostReply, HostError> {
        if !matches!(self.state, HostState::Idle | HostState::Running)
            || !self.matches_owner(&owner)
        {
            return Err(HostError::Intent);
        }
        self.engine
            .resolve_permission(&owner, &request_id, decision)?;
        Ok(HostReply::Outcome(HostOutcome::PermissionResolved))
    }

    fn prepare_prompt(&mut self, intent: HostPromptIntent) -> Result<HostReply, HostError> {
        if self.state != HostState::Idle || !self.matches_owner(&intent.owner()) {
            return Err(HostError::Intent);
        }
        let turn_id = match self.engine.prepare_prompt(&intent) {
            Ok(turn_id) => turn_id,
            Err(error) => {
                self.state = if error.refused_before_prepare() {
                    HostState::Idle
                } else {
                    HostState::Recovery
                };
                return Err(error);
            }
        };
        self.active_turn = Some(turn_id.clone());
        self.pending_prompt = true;
        self.state = HostState::Running;
        Ok(HostReply::Prepared(turn_id))
    }

    fn dispatch_prompt(
        &mut self,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
    ) -> Result<HostReply, HostError> {
        if self.state != HostState::Running
            || !self.matches_owner(&owner)
            || self.active_turn.as_ref() != Some(&turn_id)
        {
            return Err(HostError::Intent);
        }
        if !self.pending_prompt {
            return Err(HostError::State);
        }
        let outcome = (|| -> Result<HostOutcome, HostError> {
            let first = self.engine.dispatch_prompt(&owner, &turn_id)?;
            match first {
                PromptWrite::Complete(returned) if returned == turn_id => {
                    Ok(HostOutcome::PromptAccepted)
                }
                PromptWrite::ZeroBytes(returned) if returned == turn_id => {
                    match self.engine.retry_prompt(&owner, &turn_id)? {
                        PromptWrite::Complete(retry_turn_id) if retry_turn_id == turn_id => {
                            Ok(HostOutcome::PromptAccepted)
                        }
                        PromptWrite::ZeroBytes(retry_turn_id) if retry_turn_id == turn_id => {
                            self.engine.record_retry_exhausted(&owner, &turn_id)?;
                            Err(HostError::RetryExhausted)
                        }
                        PromptWrite::PossibleBytes(retry_turn_id) if retry_turn_id == turn_id => {
                            self.engine.record_delivery_unknown(&owner, &turn_id)?;
                            Err(HostError::DeliveryUnknown)
                        }
                        _ => Err(HostError::Intent),
                    }
                }
                PromptWrite::PossibleBytes(returned) if returned == turn_id => {
                    self.engine.record_delivery_unknown(&owner, &turn_id)?;
                    Err(HostError::DeliveryUnknown)
                }
                _ => Err(HostError::Intent),
            }
        })();
        match outcome {
            Ok(outcome) => {
                self.pending_prompt = false;
                Ok(HostReply::Outcome(outcome))
            }
            Err(error) => {
                self.pending_prompt = false;
                self.state = HostState::Recovery;
                Err(error)
            }
        }
    }

    fn cancel(&mut self, intent: HostCancelIntent) -> Result<HostReply, HostError> {
        let retry_begin = self.state == HostState::Recovery
            && self.pending_cancel.as_ref().is_some_and(|pending| {
                pending.intent == intent && pending.phase == CancelPhase::Begin
            });
        if !retry_begin {
            if self.state == HostState::Recovery
                && self.pending_cancel.as_ref().is_some_and(|pending| {
                    pending.intent == intent && pending.phase == CancelPhase::Dispatch
                })
            {
                return Err(HostError::RecoveryRequired);
            }
            if self.state != HostState::Running
                || !self.matches_owner(&intent.owner)
                || self.active_turn.as_ref() != Some(&intent.turn_id)
                || self.pending_prompt
            {
                return Err(HostError::Intent);
            }
            self.pending_cancel = Some(PendingCancel {
                intent: intent.clone(),
                phase: CancelPhase::Begin,
            });
        }
        if let Err(error) = self.engine.begin_cancel(&intent) {
            if matches!(error, HostError::Capacity | HostError::Intent) {
                self.pending_cancel = None;
                self.state = HostState::Running;
            } else {
                self.state = HostState::Recovery;
            }
            return Err(error);
        }
        self.pending_cancel
            .as_mut()
            .expect("cancel intent retained")
            .phase = CancelPhase::Dispatch;
        if let Err(error) = self.engine.dispatch_cancel(&intent) {
            self.state = HostState::Recovery;
            return Err(error);
        }
        self.pending_cancel = None;
        self.state = HostState::Running;
        Ok(HostReply::Outcome(HostOutcome::CancelQueued))
    }

    fn steer(&mut self, intent: super::types::HostSteerIntent) -> Result<HostReply, HostError> {
        if self.state != HostState::Running
            || !self.matches_owner(&intent.owner)
            || self.active_turn.as_ref() != Some(&intent.turn_id)
            || self.pending_prompt
            || self.pending_cancel.is_some()
        {
            return Err(HostError::Intent);
        }
        self.engine.dispatch_steer(&intent)?;
        Ok(HostReply::Outcome(HostOutcome::SteerQueued))
    }

    fn terminal(
        &mut self,
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    ) -> Result<HostReply, HostError> {
        let retry = self.state == HostState::Recovery
            && self
                .pending_terminal
                .as_ref()
                .is_some_and(|pending| pending.owner == owner && pending.cursor == cursor);
        if !retry {
            if self.state != HostState::Running
                || !self.matches_owner(&owner)
                || self.active_turn.as_ref() != Some(cursor.turn_id())
                || !cursor.state().is_terminal()
                || self.pending_prompt
            {
                return Err(HostError::Intent);
            }
            self.pending_terminal = Some(PendingTerminal {
                owner: owner.clone(),
                cursor: cursor.clone(),
            });
        }
        if let Err(error) = self.engine.accept_terminal(&cursor) {
            if matches!(error, HostError::Capacity | HostError::Intent) {
                self.pending_terminal = None;
                self.state = HostState::Running;
            } else {
                self.state = HostState::Recovery;
            }
            return Err(error);
        }
        self.active_turn = None;
        self.pending_cancel = None;
        self.pending_terminal = None;
        self.state = HostState::Idle;
        Ok(HostReply::Outcome(HostOutcome::TurnTerminal))
    }
}
