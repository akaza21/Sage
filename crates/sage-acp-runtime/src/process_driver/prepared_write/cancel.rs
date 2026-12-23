use crate::{AdapterBatchJournal, HostCancelIntent};
use sage_acp_core::{HarnessAdapter, ResourceMapper};
use sage_acp_protocol::contract::RequiredText;

use super::super::TeardownCause;
use super::{
    CancelIntent, CancelWireState, DriverError, PreparedProcessWrite, PreparedWriteError,
    PreparedWriteFailure, ProcessTreeControl, StdinTransport,
};

impl<A, J, R, T, C> PreparedProcessWrite<A, J, R, T, C>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) async fn begin_cancel(
        mut self,
        intent: &HostCancelIntent,
    ) -> Result<Self, Box<PreparedWriteFailure<Self>>> {
        if intent.owner != *self.turn.driver.runtime_owner()
            || intent.turn_id != *self.turn.dispatch.turn_id()
        {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: PreparedWriteError::Intent,
            }));
        }
        if let Some(committed) = &self.cancel_intent {
            if committed == intent {
                return Ok(self);
            }
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: PreparedWriteError::Intent,
            }));
        }
        if let Some(cursor) = self.turn.driver.latest_durable_turn_cursor().cloned()
            && let Err(error) = self.turn.dispatch.accept_adapter_commit(&cursor)
        {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: error.into(),
            }));
        }
        if self.terminal_is_durable() {
            self.cancel_intent = Some(intent.clone());
            return Ok(self);
        }
        if let Err(error) = self
            .turn
            .dispatch
            .begin_cancel(intent.client_intent_id.clone(), intent.now_millis)
            .await
        {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: error.into(),
            }));
        }
        self.cancel_intent = Some(intent.clone());
        Ok(self)
    }

    pub(crate) async fn dispatch_cancel(
        mut self,
        intent: &HostCancelIntent,
    ) -> Result<Self, Box<PreparedWriteFailure<Self>>> {
        if intent.owner != *self.turn.driver.runtime_owner()
            || intent.turn_id != *self.turn.dispatch.turn_id()
        {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: PreparedWriteError::Intent,
            }));
        }
        if self.cancel_intent.as_ref() != Some(intent) {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: PreparedWriteError::Intent,
            }));
        }
        if self.terminal_is_durable() {
            return Ok(self);
        }
        if self.cancel_wire != CancelWireState::NotAttempted {
            return Ok(self);
        }
        let Some(cancel) = self.wire_cancel() else {
            return Err(Box::new(PreparedWriteFailure {
                state: self,
                error: PreparedWriteError::Intent,
            }));
        };
        loop {
            self.cancel_attempts = self.cancel_attempts.saturating_add(1);
            let progress = self.turn.driver.dispatch_cancel(cancel.clone()).await;
            match progress {
                Ok(progress)
                    if progress.written_frames
                        == progress.cancelled_permission_frames
                            + usize::from(!progress.cancel_deferred)
                        && progress.zero_byte_failures == 0 =>
                {
                    self.cancel_wire = CancelWireState::Complete;
                    return Ok(self);
                }
                Ok(progress)
                    if progress.written_frames == progress.cancelled_permission_frames
                        && progress.zero_byte_failures == 1
                        && self.cancel_attempts < 2 =>
                {
                    continue;
                }
                Ok(progress)
                    if progress.written_frames == progress.cancelled_permission_frames
                        && progress.zero_byte_failures == 1 =>
                {
                    let _ = self.turn.driver.request_host_termination();
                    return Err(Box::new(PreparedWriteFailure {
                        state: self,
                        error: PreparedWriteError::Driver(DriverError::TeardownRequired(
                            TeardownCause::HostTermination,
                        )),
                    }));
                }
                Err(DriverError::TeardownRequired(cause)) => {
                    self.cancel_wire = CancelWireState::Teardown;
                    return Err(Box::new(PreparedWriteFailure {
                        state: self,
                        error: PreparedWriteError::Driver(DriverError::TeardownRequired(cause)),
                    }));
                }
                Ok(_) => {
                    return Err(Box::new(PreparedWriteFailure {
                        state: self,
                        error: PreparedWriteError::Intent,
                    }));
                }
                Err(error) => {
                    return Err(Box::new(PreparedWriteFailure {
                        state: self,
                        error: PreparedWriteError::Driver(error),
                    }));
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
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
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
