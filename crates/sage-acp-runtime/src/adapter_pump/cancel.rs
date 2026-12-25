use sage_acp_core::{AdapterCommand, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageServerRequestId, SageTurnId},
    lifecycle::ServerRequestState,
};
use sage_core::limits::LIMITS;

use super::{
    AdapterPump, QueueDisposition,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::{AdapterPumpError, TeardownReason},
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(crate) async fn queue_cancelled_permissions(
        &mut self,
        session_id: &SageAgentSessionId,
        epoch: RuntimeEpoch,
        turn_id: &SageTurnId,
        client_message_id: &RequiredText<512>,
        now_millis: i64,
    ) -> Result<usize, AdapterPumpError> {
        self.validate_cancel_owner(session_id, epoch, turn_id, client_message_id)?;
        let limit = LIMITS.queues.server_requests_per_session as usize;
        let mut intents = Vec::new();
        let mut egress = Vec::new();
        intents
            .try_reserve_exact(limit)
            .map_err(|_| AdapterPumpError::BatchCapacity)?;
        egress
            .try_reserve_exact(limit)
            .map_err(|_| AdapterPumpError::BatchCapacity)?;
        for pending in self
            .pending_permissions
            .iter()
            .filter(|pending| pending.settles_as.is_none())
        {
            if intents.len() >= limit {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired(
                    TeardownReason::PendingPermissionLimit,
                ));
            }
            let external_request_id =
                SageServerRequestId::parse(pending.intent.external_request_id.as_str())
                    .map_err(|_| AdapterPumpError::Intent)?;
            egress.extend(self.adapter.cancel_permission(&external_request_id)?);
            intents.push(pending.intent.clone());
        }
        for intent in &intents {
            let revision = self
                .journal
                .transition_permission(intent, ServerRequestState::Cancelled, now_millis)
                .await
                .map_err(|error| {
                    self.teardown = true;
                    match error {
                        PumpJournalError::Rejected(reason) => AdapterPumpError::TeardownRequired(
                            TeardownReason::JournalRejected(reason),
                        ),
                        PumpJournalError::CommitUnknown => {
                            AdapterPumpError::TeardownRequired(TeardownReason::CancelFailed)
                        }
                    }
                })?;
            self.publish_revision(revision)?;
        }
        for value in &egress {
            if self.adapter.commit_mandatory_egress(value.token()).is_err() {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired(
                    TeardownReason::MandatoryCommitFailed,
                ));
            }
        }
        let frames = egress.len();
        for value in egress {
            self.enqueue_cancelled_permission(value)?;
        }
        self.pending_permissions
            .retain(|pending| pending.settles_as.is_some());
        Ok(frames)
    }

    pub fn queue_cancel_notification(
        &mut self,
        session_id: &SageAgentSessionId,
        epoch: RuntimeEpoch,
        turn_id: &SageTurnId,
        client_message_id: &RequiredText<512>,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        self.validate_cancel_owner(session_id, epoch, turn_id, client_message_id)?;
        if self.adapter.defer_cancel() {
            return Ok(QueueDisposition::Deferred);
        }
        let egress = self.adapter.command(AdapterCommand::Cancel)?;
        self.enqueue(egress)
    }

    pub(crate) fn cancel_unfinished(&self) -> bool {
        self.adapter.cancel_unfinished()
    }

    fn validate_cancel_owner(
        &self,
        session_id: &SageAgentSessionId,
        epoch: RuntimeEpoch,
        turn_id: &SageTurnId,
        client_message_id: &RequiredText<512>,
    ) -> Result<(), AdapterPumpError> {
        self.ensure_live()?;
        let active = &self.intent.active_turn;
        if session_id != &self.intent.owner.session_id
            || epoch != self.intent.owner.runtime_epoch
            || turn_id != &active.turn_id
            || client_message_id != &active.client_message_id
            || self.terminal.is_some()
        {
            return Err(AdapterPumpError::NoActiveTurn);
        }
        Ok(())
    }
}
