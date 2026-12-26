use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use sage_core::limits::LIMITS;

use super::super::{
    mailbox::{HostMailbox, Reply},
    types::{
        Completion, ConfigCompletionSink, HostCommand, HostError, HostOutcome, HostReply,
        HostState, NativeRpcCompletionSink, PendingOperation, RuntimeEngine,
    },
};
use super::{Actor, expired};

impl<E: RuntimeEngine> Actor<E> {
    pub(super) fn apply_queued_config(&mut self, mailbox: &Arc<HostMailbox>) {
        if self.state != HostState::Idle || self.pending_config.is_some() {
            return;
        }
        let Some(intent) = self.queued_config.take() else {
            return;
        };
        let (reply, _answer) = mpsc::sync_channel(1);
        let deadline = Instant::now() + Duration::from_millis(LIMITS.deadlines_ms.ordinary_rpc);
        self.begin_configure_session(
            HostCommand::ConfigureSession(intent),
            reply,
            deadline,
            mailbox,
        );
    }

    pub(super) fn begin_configure_session(
        &mut self,
        command: HostCommand,
        reply: Reply,
        deadline: Instant,
        mailbox: &Arc<HostMailbox>,
    ) {
        let command = match command {
            HostCommand::ConfigureNextTurn(intent)
                if self.state == HostState::Running && self.matches_owner(&intent.owner) =>
            {
                self.queued_config = Some(intent);
                let _ = reply.send(Ok(HostReply::Outcome(HostOutcome::SessionConfigured)));
                return;
            }
            HostCommand::ConfigureNextTurn(intent) => HostCommand::ConfigureSession(intent),
            command => command,
        };
        let (owner, passive) = match &command {
            HostCommand::ConfigureSession(intent) => (&intent.owner, false),
            HostCommand::NativeRpc(intent) => (&intent.owner, intent.passive()),
            _ => return,
        };
        let refusal = if Instant::now() >= deadline {
            Some(HostError::NotDispatched)
        } else if self.pending_config.is_some() {
            Some(HostError::State)
        } else if !self.is_live(owner) {
            Some(HostError::Intent)
        } else {
            None
        };
        if let Some(error) = refusal {
            let _ = reply.send(Err(error));
            return;
        }
        let id = self.next_operation();
        self.pending_config = Some(PendingOperation {
            id,
            reply,
            deadline,
            passive,
        });
        let mailbox = Arc::clone(mailbox);
        let complete = move |result| mailbox.complete_config(Completion { id, result });
        let begun = match &command {
            HostCommand::NativeRpc(intent) => {
                let completion = NativeRpcCompletionSink::new(move |result| {
                    complete(result.map(HostReply::NativeRpc));
                });
                self.engine.begin_native_rpc(intent, deadline, completion)
            }
            HostCommand::ConfigureSession(intent) => {
                let completion = ConfigCompletionSink::new(move |result| {
                    complete(result.map(|()| HostReply::Outcome(HostOutcome::SessionConfigured)));
                });
                self.engine
                    .begin_configure_session(intent, deadline, completion)
            }
            _ => Err(HostError::State),
        };
        match begun {
            Ok(()) => {}
            Err(HostError::Deadline) if passive => self.expire_pending_config(),
            Err(error) => self.fail_pending_config(error),
        }
    }

    pub(super) fn complete_config(&mut self, completion: Completion) {
        if !completion.answers(&self.pending_config) {
            return;
        }
        if expired(&self.pending_config) {
            self.expire_pending_config();
            return;
        }
        if let Err(error) = &completion.result {
            self.apply_config_error(error);
        }
        self.settle_pending_config(completion.result);
    }

    pub(super) fn fail_pending_config(&mut self, error: HostError) {
        self.apply_config_error(&error);
        self.settle_pending_config(Err(error));
    }

    pub(super) fn expire_pending_config(&mut self) {
        let Some(pending) = &self.pending_config else {
            return;
        };
        self.engine.abandon_configuration(pending.deadline);
        if pending.passive {
            self.settle_pending_config(Err(HostError::Deadline));
        } else {
            self.fail_pending_config(HostError::Deadline);
        }
    }

    pub(super) fn settle_pending_config(&mut self, result: Result<HostReply, HostError>) {
        if let Some(pending) = self.pending_config.take() {
            let _ = pending.reply.send(result);
        }
    }

    fn apply_config_error(&mut self, error: &HostError) {
        if matches!(
            error,
            HostError::Unavailable
                | HostError::DeliveryUnknown
                | HostError::RecoveryRequired
                | HostError::Deadline
                | HostError::Closed
        ) {
            self.state = HostState::Recovery;
        }
    }
}
