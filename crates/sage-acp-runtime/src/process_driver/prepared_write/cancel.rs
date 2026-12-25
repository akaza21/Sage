use crate::{AdapterBatchJournal, HostCancelIntent};
use sage_acp_protocol::contract::RequiredText;

use super::super::TeardownCause;
use super::{
    CancelIntent, CancelWireState, DriverError, HarnessProcess, PreparedProcessWrite,
    PreparedWriteError,
};

impl<H: HarnessProcess, J: AdapterBatchJournal> PreparedProcessWrite<H, J> {
    fn owns_cancel(&self, intent: &HostCancelIntent) -> bool {
        intent.owner == *self.turn.driver.runtime_owner()
            && intent.turn_id == *self.turn.dispatch.turn_id()
    }

    pub(crate) async fn begin_cancel(
        &mut self,
        intent: &HostCancelIntent,
    ) -> Result<(), PreparedWriteError> {
        if !self.owns_cancel(intent) {
            return Err(PreparedWriteError::Intent);
        }
        if let Some(committed) = &self.cancel_intent {
            return if committed == intent {
                Ok(())
            } else {
                Err(PreparedWriteError::Intent)
            };
        }
        if let Some(cursor) = self.turn.driver.latest_durable_turn_cursor() {
            self.turn.dispatch.accept_adapter_commit(cursor)?;
        }
        if !self.terminal_is_durable() {
            self.turn
                .dispatch
                .begin_cancel(intent.client_intent_id.clone(), intent.now_millis)
                .await?;
        }
        self.cancel_intent = Some(intent.clone());
        Ok(())
    }

    pub(crate) async fn dispatch_cancel(
        &mut self,
        intent: &HostCancelIntent,
    ) -> Result<(), PreparedWriteError> {
        if !self.owns_cancel(intent) || self.cancel_intent.as_ref() != Some(intent) {
            return Err(PreparedWriteError::Intent);
        }
        if self.terminal_is_durable() || self.cancel_wire != CancelWireState::NotAttempted {
            return Ok(());
        }
        let cancel = self.wire_cancel().ok_or(PreparedWriteError::Intent)?;
        loop {
            self.cancel_attempts = self.cancel_attempts.saturating_add(1);
            match self.turn.driver.dispatch_cancel(cancel.clone()).await {
                Ok(progress)
                    if progress.written_frames
                        == progress.cancelled_permission_frames
                            + usize::from(!progress.cancel_deferred)
                        && progress.zero_byte_failures == 0 =>
                {
                    self.cancel_wire = CancelWireState::Complete;
                    return Ok(());
                }
                Ok(progress)
                    if progress.written_frames == progress.cancelled_permission_frames
                        && progress.zero_byte_failures == 1 =>
                {
                    if self.cancel_attempts < 2 {
                        continue;
                    }
                    let _ = self.turn.driver.request_host_termination();
                    return Err(PreparedWriteError::Driver(DriverError::TeardownRequired(
                        TeardownCause::HostTermination,
                    )));
                }
                Ok(_) => return Err(PreparedWriteError::Intent),
                Err(error) => {
                    if matches!(error, DriverError::TeardownRequired(_)) {
                        self.cancel_wire = CancelWireState::Teardown;
                    }
                    return Err(PreparedWriteError::Driver(error));
                }
            }
        }
    }

    pub(crate) async fn stop_unfinished_turn(&mut self) {
        let mut untold = self.cancel_wire == CancelWireState::NotAttempted;
        while (untold || self.turn.driver.cancel_unfinished())
            && let Some(cancel) = self.wire_cancel()
            && self.turn.driver.dispatch_cancel(cancel).await.is_ok()
        {
            untold = false;
        }
    }

    fn wire_cancel(&self) -> Option<CancelIntent> {
        let owner = self.turn.driver.runtime_owner();
        let turn_id = self.turn.dispatch.turn_id();
        Some(CancelIntent {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
            client_message_id: RequiredText::new("clientMessageId", turn_id.as_str().to_owned())
                .ok()?,
        })
    }

    pub(crate) fn cancel_intent(&self) -> Option<&HostCancelIntent> {
        self.cancel_intent.as_ref()
    }

    pub(crate) fn cancel_was_dispatched(&self) -> bool {
        self.cancel_wire == CancelWireState::Complete
    }

    pub(crate) fn cancel_requires_convergence(&self) -> bool {
        self.cancel_wire == CancelWireState::Teardown
    }

    fn terminal_is_durable(&self) -> bool {
        self.turn
            .driver
            .latest_durable_turn_cursor()
            .is_some_and(|cursor| {
                cursor.turn_id() == self.turn.dispatch.turn_id() && cursor.state().is_terminal()
            })
    }
}
