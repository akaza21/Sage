use std::{sync::Arc, time::Instant};

use super::super::{
    mailbox::{HostMailbox, Reply},
    types::{
        Completion, HostError, HostOutcome, HostReply, HostState, HostSteerIntent,
        PendingOperation, RuntimeEngine, SteerCompletionSink,
    },
};
use super::{Actor, expired};

impl<E: RuntimeEngine> Actor<E> {
    pub(super) fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        reply: Reply,
        deadline: Instant,
        mailbox: &Arc<HostMailbox>,
    ) {
        self.expire_pending_steer();
        let refusal = if Instant::now() >= deadline {
            Some(HostError::Deadline)
        } else if self.pending_steer.is_some()
            || !self.is_running(&intent.owner, &intent.turn_id)
            || self.pending_prompt
            || self.pending_cancel.is_some()
        {
            Some(HostError::Intent)
        } else {
            None
        };
        if let Some(error) = refusal {
            let _ = reply.send(Err(error));
            return;
        }
        let id = self.next_operation();
        self.pending_steer = Some(PendingOperation {
            id,
            reply,
            deadline,
            passive: false,
        });
        let mailbox = Arc::clone(mailbox);
        let completion = SteerCompletionSink::new(move |result| {
            let result = result.map(|()| HostReply::Outcome(HostOutcome::SteerQueued));
            mailbox.complete_steer(Completion { id, result });
        });
        if let Err(error) = self.engine.begin_steer(intent, deadline, completion) {
            self.settle_pending_steer(Err(error));
        }
    }

    pub(super) fn complete_steer(&mut self, completion: Completion) {
        if !completion.answers(&self.pending_steer) {
            return;
        }
        self.expire_pending_steer();
        if self.pending_steer.is_some()
            && matches!(
                completion.result,
                Err(HostError::Unavailable | HostError::RecoveryRequired | HostError::Closed)
            )
        {
            self.state = HostState::Recovery;
        }
        self.settle_pending_steer(completion.result);
    }

    pub(super) fn expire_pending_steer(&mut self) {
        if expired(&self.pending_steer) {
            self.settle_pending_steer(Err(HostError::SteerOutcomeUnknown));
        }
    }

    pub(super) fn settle_pending_steer(&mut self, result: Result<HostReply, HostError>) {
        if let Some(pending) = self.pending_steer.take() {
            let _ = pending.reply.send(result);
        }
    }
}
