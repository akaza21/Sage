use crate::CoordinatorZeroToken;
use crate::SqliteAdapterBatchJournal;
use crate::{AdapterBatchJournal, CoordinatorError, HostCancelIntent};
use sage_acp_core::Prompt;
use sage_acp_store::{AdapterTurnCursor, SendObservation};

use super::{
    CancelIntent, CompletedDriverParts, DriverError, DriverMailbox, HarnessProcess,
    PreparedDriverTurn, WriteFenceError,
};

mod cancel;
mod delivery;
mod send;
mod steer;

use delivery::PromptDelivery;
use steer::PendingSteer;

#[derive(Debug, thiserror::Error)]
pub enum PreparedWriteError {
    #[error("the prepared prompt identity is invalid")]
    Intent,
    #[error("the durable Turn transition failed")]
    Coordinator(#[from] CoordinatorError),
    #[error("the process write failed")]
    Driver(DriverError),
    #[error("the write observation cannot cross this fence")]
    Fence(#[from] WriteFenceError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CancelWireState {
    NotAttempted,
    Complete,
    Teardown,
}

pub struct PreparedProcessWrite<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    pub turn: PreparedDriverTurn<H, J>,
    delivery: PromptDelivery,
    cancel_intent: Option<HostCancelIntent>,
    cancel_wire: CancelWireState,
    cancel_attempts: u8,
    durable_mutation_unknown: bool,
    pending_steer: Option<PendingSteer>,
}

impl<H: HarnessProcess, J: AdapterBatchJournal> PreparedProcessWrite<H, J> {
    pub fn new(
        turn: PreparedDriverTurn<H, J>,
        prompt: Prompt,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Self {
        let turn_id = turn.dispatch.turn_id();
        debug_assert_ne!(
            turn.driver.runtime_owner().runtime_epoch,
            sage_acp_protocol::contract::RuntimeEpoch::ZERO
        );
        Self {
            delivery: PromptDelivery::new(turn_id.clone(), prompt, access_mode),
            turn,
            cancel_intent: None,
            cancel_wire: CancelWireState::NotAttempted,
            cancel_attempts: 0,
            durable_mutation_unknown: false,
            pending_steer: None,
        }
    }

    pub(crate) fn started_by_harness(turn: PreparedDriverTurn<H, J>) -> Self {
        Self {
            delivery: PromptDelivery::delivered(turn.dispatch.turn_id().clone()),
            turn,
            cancel_intent: None,
            cancel_wire: CancelWireState::NotAttempted,
            cancel_attempts: 0,
            durable_mutation_unknown: false,
            pending_steer: None,
        }
    }

    pub(crate) fn mark_durable_mutation_unknown(&mut self) {
        self.durable_mutation_unknown = true;
        let _ = self.turn.driver.request_host_termination();
    }

    pub(crate) fn durable_mutation_unknown(&self) -> bool {
        self.durable_mutation_unknown
    }

    pub(crate) async fn reconcile_durable_mutation_unknown(
        &mut self,
        now_millis: i64,
    ) -> Result<sage_acp_store::TurnMutation, PreparedWriteError> {
        if !self.durable_mutation_unknown {
            return Err(PreparedWriteError::Intent);
        }
        let mutation = self
            .turn
            .dispatch
            .reconcile_commit_unknown(now_millis)
            .await?;
        self.durable_mutation_unknown = false;
        Ok(mutation)
    }

    pub async fn observe(
        &mut self,
        observation: SendObservation,
        now_millis: i64,
    ) -> Result<(), PreparedWriteError> {
        if self.durable_mutation_unknown {
            return Err(PreparedWriteError::Intent);
        }
        let terminal_reason = self.turn.driver.terminal_outcome();
        self.turn
            .dispatch
            .observe(observation, terminal_reason, now_millis)
            .await?;
        self.accept_observation(observation)
    }

    pub(crate) fn projection_retry_pending(&self) -> bool {
        self.turn.dispatch.projection_retry_pending()
    }

    pub(crate) fn retry_observation_projection(
        &mut self,
        observation: SendObservation,
    ) -> Result<(), PreparedWriteError> {
        self.turn.dispatch.retry_projection()?;
        self.accept_observation(observation)
    }

    fn accept_observation(
        &mut self,
        observation: SendObservation,
    ) -> Result<(), PreparedWriteError> {
        self.delivery
            .accept_observation(self.turn.dispatch.turn_id(), observation)?;
        if observation == SendObservation::CompleteBytes {
            self.turn.driver.title_started();
        }
        Ok(())
    }

    pub(crate) fn accept_terminal(
        &mut self,
        cursor: &AdapterTurnCursor,
    ) -> Result<(), PreparedWriteError> {
        if !cursor.state().is_terminal() || cursor.turn_id() != self.turn.dispatch.turn_id() {
            return Err(PreparedWriteError::Intent);
        }
        self.turn.dispatch.accept_adapter_commit(cursor)?;
        Ok(())
    }

    pub(crate) fn accept_latest_durable_terminal(&mut self) -> Result<(), PreparedWriteError> {
        if let Some(cursor) = self.turn.driver.latest_durable_turn_cursor()
            && cursor.state().is_terminal()
        {
            self.turn.dispatch.accept_adapter_commit(cursor)?;
        }
        Ok(())
    }

    pub(crate) fn try_into_completed(
        mut self,
        mailbox: &DriverMailbox,
    ) -> Result<CompletedDriverParts<H, J>, Box<(Self, DriverError)>> {
        match self.turn.driver.try_complete_turn(mailbox) {
            Ok(completed) => Ok(completed),
            Err(failure) => {
                self.turn.driver = failure.driver;
                Err(Box::new((self, failure.error)))
            }
        }
    }

    pub(crate) fn stdout_allowed(&self) -> bool {
        self.delivery.fence().stdout_allowed()
    }

    pub(crate) fn awaiting_write_observation(&self) -> bool {
        self.delivery.fence().awaiting_observation()
    }

    pub(crate) fn ready_for_write(&self) -> bool {
        !self.durable_mutation_unknown && self.delivery.fence().ready_for_write()
    }

    pub(crate) fn has_durable_terminal(&self) -> bool {
        self.turn.dispatch.is_terminal()
    }

    pub(crate) fn durable_turn_state(&self) -> sage_acp_protocol::lifecycle::TurnState {
        self.turn.dispatch.state()
    }

    pub(crate) fn close_stdin(&mut self) {
        self.turn.driver.close_stdin();
    }

    pub(crate) fn write_close_session(&mut self) {
        let _ = self.turn.driver.dispatch_close_session();
    }

    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        let Ok(proof) = token.try_into_coordinator_proof(self.turn.driver.owner.clone()) else {
            return;
        };
        let Some(lease) = self.turn.driver.lease.as_mut() else {
            return;
        };
        let _ = lease.park_after_shutdown(proof).await;
    }
}
