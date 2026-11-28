use super::super::{
    mailbox::{Envelope, HostMailbox},
    types::{
        ConfigCompletion, ConfigCompletionSink, HostError, HostOutcome, HostReply, HostState,
        NativeRpcCompletion, NativeRpcCompletionSink, PendingHostConfig, RuntimeEngine,
    },
};
use super::Actor;

impl<E: RuntimeEngine> Actor<E> {
    /// A change asked while a turn runs waits for the turn's end in one
    /// slot, where a later pick replaces an earlier one; it is then sent
    /// like any other. Outside a turn it is sent at once.
    fn queue_for_next_turn(&mut self, envelope: Envelope) -> Option<Envelope> {
        let super::super::types::HostCommand::ConfigureNextTurn(intent) = envelope.command else {
            return Some(envelope);
        };
        if self.state == HostState::Running && self.matches_owner(&intent.owner) {
            self.queued_config = Some(intent);
            let _ = envelope
                .reply
                .send(Ok(HostReply::Outcome(HostOutcome::SessionConfigured)));
            return None;
        }
        Some(Envelope {
            command: super::super::types::HostCommand::ConfigureSession(intent),
            ..envelope
        })
    }

    /// Sends the waiting change once the turn has ended. Its asker was
    /// answered when it was queued, so the outcome has no one to reach.
    pub(super) fn apply_queued_config(&mut self, mailbox: &std::sync::Arc<HostMailbox>) {
        if self.state != HostState::Idle || self.pending_config.is_some() {
            return;
        }
        let Some(intent) = self.queued_config.take() else {
            return;
        };
        let (reply, _answer) = std::sync::mpsc::sync_channel(1);
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.ordinary_rpc);
        self.begin_configure_session(
            Envelope {
                command: super::super::types::HostCommand::ConfigureSession(intent),
                reply,
                deadline,
            },
            mailbox,
        );
    }

    pub(super) fn begin_configure_session(
        &mut self,
        envelope: Envelope,
        mailbox: &std::sync::Arc<HostMailbox>,
    ) {
        let Some(envelope) = self.queue_for_next_turn(envelope) else {
            return;
        };
        let Envelope {
            command,
            reply,
            deadline,
        } = envelope;
        let (owner, native_rpc, passive) = match &command {
            super::super::types::HostCommand::ConfigureSession(intent) => {
                (intent.owner.clone(), false, false)
            }
            super::super::types::HostCommand::NativeRpc(intent) => {
                (intent.owner.clone(), true, intent.passive())
            }
            _ => {
                let _ = reply.send(Err(HostError::State));
                return;
            }
        };
        if std::time::Instant::now() >= deadline {
            let _ = reply.send(Err(HostError::NotDispatched));
            return;
        }
        if self.pending_config.is_some() {
            let _ = reply.send(Err(HostError::State));
            return;
        }
        if !matches!(self.state, HostState::Idle | HostState::Running)
            || !self.matches_owner(&owner)
        {
            let _ = reply.send(Err(HostError::Intent));
            return;
        }
        let Some(operation_id) = self.next_config_operation.checked_add(1) else {
            let _ = reply.send(Err(HostError::Capacity));
            return;
        };
        self.next_config_operation = operation_id;
        self.pending_config = Some(PendingHostConfig {
            operation_id,
            owner,
            reply,
            deadline,
            native_rpc,
            passive,
        });
        let begin = match command {
            super::super::types::HostCommand::ConfigureSession(intent) => {
                let completion_owner = self.pending_config.as_ref().unwrap().owner.clone();
                let mailbox = std::sync::Arc::clone(mailbox);
                let completion = ConfigCompletionSink::new(move |result| {
                    mailbox.complete_config(ConfigCompletion {
                        operation_id,
                        owner: completion_owner,
                        result,
                    });
                });
                self.engine
                    .begin_configure_session(&intent, deadline, completion)
            }
            super::super::types::HostCommand::NativeRpc(intent) => {
                let completion_owner = self.pending_config.as_ref().unwrap().owner.clone();
                let mailbox = std::sync::Arc::clone(mailbox);
                let completion = NativeRpcCompletionSink::new(move |result| {
                    mailbox.complete_native_rpc(NativeRpcCompletion {
                        operation_id,
                        owner: completion_owner,
                        result,
                    });
                });
                self.engine.begin_native_rpc(&intent, deadline, completion)
            }
            _ => unreachable!(),
        };
        match begin {
            Ok(()) => {}
            Err(HostError::Deadline) if passive => self.expire_pending_config(),
            Err(error) => self.fail_pending_config(error),
        }
    }

    pub(super) fn complete_config(&mut self, completion: ConfigCompletion) {
        let matches = self.pending_config.as_ref().is_some_and(|pending| {
            !pending.native_rpc
                && pending.operation_id == completion.operation_id
                && pending.owner == completion.owner
        });
        if !matches {
            return;
        }
        let pending = self.pending_config.take().expect("matched pending config");
        if std::time::Instant::now() >= pending.deadline {
            self.engine.abandon_configuration(pending.deadline);
            self.apply_config_error(&HostError::Deadline);
            let _ = pending.reply.send(Err(HostError::Deadline));
            return;
        }
        if let Err(error) = &completion.result {
            self.apply_config_error(error);
        }
        let reply = completion
            .result
            .map(|()| HostReply::Outcome(HostOutcome::SessionConfigured));
        let _ = pending.reply.send(reply);
    }

    pub(super) fn complete_native_rpc(&mut self, completion: NativeRpcCompletion) {
        let matches = self.pending_config.as_ref().is_some_and(|pending| {
            pending.native_rpc
                && pending.operation_id == completion.operation_id
                && pending.owner == completion.owner
        });
        if !matches {
            return;
        }
        let pending = self.pending_config.take().expect("matched native RPC");
        if std::time::Instant::now() >= pending.deadline {
            self.engine.abandon_configuration(pending.deadline);
            if !pending.passive {
                self.apply_config_error(&HostError::Deadline);
            }
            let _ = pending.reply.send(Err(HostError::Deadline));
            return;
        }
        if let Err(error) = &completion.result {
            self.apply_config_error(error);
        }
        let _ = pending
            .reply
            .send(completion.result.map(HostReply::NativeRpc));
    }

    pub(super) fn fail_pending_config(&mut self, error: HostError) {
        self.apply_config_error(&error);
        self.settle_pending_config(error);
    }

    /// A passive read that misses its deadline is abandoned; the runtime
    /// keeps serving.
    pub(super) fn expire_pending_config(&mut self) {
        let Some(pending) = self.pending_config.as_ref() else {
            return;
        };
        self.engine.abandon_configuration(pending.deadline);
        if pending.passive {
            self.settle_pending_config(HostError::Deadline);
        } else {
            self.fail_pending_config(HostError::Deadline);
        }
    }

    pub(super) fn settle_pending_config(&mut self, error: HostError) {
        let Some(pending) = self.pending_config.take() else {
            return;
        };
        let _ = pending.reply.send(Err(error));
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
