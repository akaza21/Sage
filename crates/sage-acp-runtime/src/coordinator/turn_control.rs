use sage_acp_protocol::{contract::ClientIntentId, lifecycle::TurnTerminalOutcome};
use sage_acp_store::{AdapterTurnCursor, BeginCancelCommand, MutationDisposition};

use super::*;

impl ActiveDispatch {
    pub async fn begin_cancel(
        &mut self,
        client_intent_id: ClientIntentId,
        now_millis: i64,
    ) -> Result<TurnMutation, CoordinatorError> {
        self.command.now_millis = now_millis;
        let mutation = StoreMutation::BeginCancel(BeginCancelCommand {
            turn: self.command.clone(),
            client_intent_id,
        });
        let mutation = self.commit_turn(JournalLane::Control, mutation).await?;
        self.accept_mutation(&mutation)?;
        Ok(mutation)
    }

    pub fn accept_adapter_commit(
        &mut self,
        cursor: &AdapterTurnCursor,
    ) -> Result<MutationDisposition, CoordinatorError> {
        if cursor.turn_id() != &self.command.turn_id {
            return Err(CoordinatorError::AdapterCursorForeign);
        }
        if cursor.revision() < self.command.expected_revision
            || cursor.projection_revision() < self.accepted.projection_revision
        {
            return Err(CoordinatorError::AdapterCursorStale);
        }
        let disposition = if cursor.revision() == self.command.expected_revision {
            if cursor.state() != self.accepted.state
                || cursor.delivery_state() != self.accepted.delivery
            {
                return Err(CoordinatorError::AdapterCursorStale);
            }
            MutationDisposition::Duplicate
        } else {
            if self.lease.is_none() {
                return Err(CoordinatorError::AdapterCursorStale);
            }
            self.command.expected_revision = cursor.revision();
            self.accepted.state = cursor.state();
            self.accepted.delivery = cursor.delivery_state();
            MutationDisposition::Applied
        };
        self.accepted.projection_revision = cursor.projection_revision();
        self.release_finished()?;
        Ok(disposition)
    }
}

impl ActiveDispatch {
    pub fn turn_id(&self) -> &sage_acp_protocol::contract::SageTurnId {
        &self.command.turn_id
    }

    pub fn is_terminal(&self) -> bool {
        self.accepted.state.is_terminal()
    }

    pub fn state(&self) -> sage_acp_protocol::lifecycle::TurnState {
        self.accepted.state
    }

    pub(crate) fn projection_retry_pending(&self) -> bool {
        self.projection_retry_pending
    }

    pub(crate) async fn reconcile_commit_unknown(
        &mut self,
        now_millis: i64,
    ) -> Result<TurnMutation, CoordinatorError> {
        if self.commit_unknown_reconciliations >= 2 {
            return Err(CoordinatorError::RetryExhausted);
        }
        self.commit_unknown_reconciliations += 1;
        self.command.now_millis = now_millis;
        let lookup = StoreMutation::LookupActiveTurn(self.command.clone());
        let commit = commit(&self.journal, JournalLane::Control, lookup, now_millis).await?;
        let mutation = match commit.results.as_slice() {
            [StoreMutationResult::ActiveTurnLookup(Some(mutation))]
                if mutation.projection_revision == commit.projection_revision
                    && mutation.revision >= self.command.expected_revision =>
            {
                mutation.clone()
            }
            _ => return Err(CoordinatorError::JournalProtocol),
        };
        self.record(&mutation);
        self.release_finished()?;
        self.journal.release_unknown_reservations();
        Ok(mutation)
    }

    pub(crate) fn retry_projection(&mut self) -> Result<(), CoordinatorError> {
        if !self.projection_retry_pending {
            return Err(CoordinatorError::Intent);
        }
        self.publish_current_projection()
    }

    pub async fn begin_send(&mut self, now_millis: i64) -> Result<TurnMutation, CoordinatorError> {
        if self.attempts >= 2 {
            return Err(CoordinatorError::RetryExhausted);
        }
        self.command.now_millis = now_millis;
        let mutation = StoreMutation::BeginSend(self.command.clone());
        let mutation = self.commit_turn(JournalLane::Data, mutation).await?;
        self.attempts += 1;
        self.accept_mutation(&mutation)?;
        Ok(mutation)
    }

    pub async fn observe(
        &mut self,
        observation: SendObservation,
        terminal_reason: Option<TurnTerminalOutcome>,
        now_millis: i64,
    ) -> Result<TurnMutation, CoordinatorError> {
        self.command.now_millis = now_millis;
        let lane = if matches!(observation, SendObservation::ProcessLost) {
            JournalLane::Control
        } else {
            JournalLane::Data
        };
        let mutation = StoreMutation::ObserveSend {
            command: self.command.clone(),
            observation,
            terminal_reason,
        };
        let mutation = self.commit_turn(lane, mutation).await?;
        let acceptance = self.accept_mutation(&mutation);
        self.release_finished()?;
        acceptance?;
        Ok(mutation)
    }

    async fn commit_turn(
        &self,
        lane: JournalLane,
        mutation: StoreMutation,
    ) -> Result<TurnMutation, CoordinatorError> {
        let commit = commit(&self.journal, lane, mutation, self.command.now_millis).await?;
        match commit.results.as_slice() {
            [StoreMutationResult::Turn(mutation)]
                if commit.projection_revision == mutation.projection_revision =>
            {
                Ok(mutation.clone())
            }
            _ => Err(CoordinatorError::JournalProtocol),
        }
    }

    fn record(&mut self, mutation: &TurnMutation) {
        self.command.expected_revision = mutation.revision;
        self.accepted = AcceptedTurn {
            state: mutation.state,
            delivery: mutation.delivery_state,
            projection_revision: mutation.projection_revision,
        };
    }

    fn release_finished(&mut self) -> Result<(), CoordinatorError> {
        if self.accepted.state.is_terminal()
            && let Some(lease) = self.lease.take()
        {
            lease.terminal_committed()?;
        }
        Ok(())
    }

    fn accept_mutation(&mut self, mutation: &TurnMutation) -> Result<(), CoordinatorError> {
        self.record(mutation);
        self.projection_retry_pending = true;
        self.publish_current_projection()
    }

    fn publish_current_projection(&mut self) -> Result<(), CoordinatorError> {
        self.publish(TurnNotice::possible_if(
            self.accepted.state.is_notified_outcome(),
        ))?;
        self.projection_retry_pending = false;
        Ok(())
    }

    pub(super) fn publish(&self, notice: TurnNotice) -> Result<(), CoordinatorError> {
        publish(
            self.publisher.as_ref(),
            &self.command.owner,
            self.accepted.projection_revision,
            notice,
        )
    }
}
