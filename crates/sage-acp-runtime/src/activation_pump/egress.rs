use super::*;
use sage_acp_core::EgressTransport;

impl<A: HarnessAdapter, J: ActivationJournal, R: ResourceMapper> ActivationPump<A, J, R> {
    pub fn flush_one<T: EgressTransport>(
        &mut self,
        transport: &mut T,
    ) -> Result<ActivationFlush, ActivationPumpError> {
        self.ensure_live()?;
        let Some(egress) = self.egress.pop() else {
            return Ok(ActivationFlush::Idle);
        };
        let outcome = transport.write(egress.frame());
        let is_reply = egress.token().is_reply();
        let token = egress.into_token();
        let resolution = EgressResolution::from(outcome);
        let disposition = match outcome {
            FrameWriteOutcome::Complete => ActivationFlush::Written,
            FrameWriteOutcome::ZeroByteFailure => ActivationFlush::RetriedZeroBytes,
            FrameWriteOutcome::DeliveryUnknown { .. } => ActivationFlush::DeliveryUnknown,
        };
        let resolved = self.adapter.resolve_egress(token, resolution);
        if matches!(outcome, FrameWriteOutcome::DeliveryUnknown { .. }) {
            self.fail_closed();
            return Ok(ActivationFlush::DeliveryUnknown);
        }
        if resolved.is_err() {
            self.fail_closed();
            return Err(ActivationPumpError::TeardownRequired);
        }
        if is_reply {
            if self.phase == Phase::Initialized && self.queues_empty() {
                self.queue_session()?;
            }
            return Ok(disposition);
        }
        match outcome {
            FrameWriteOutcome::DeliveryUnknown { .. } => unreachable!("handled above"),
            FrameWriteOutcome::ZeroByteFailure => {
                self.retry_zero_bytes()?;
                Ok(disposition)
            }
            FrameWriteOutcome::Complete => {
                self.advance_after_write()?;
                Ok(disposition)
            }
        }
    }

    pub(super) fn enqueue(&mut self, value: AdapterEgress) -> Result<(), ActivationPumpError> {
        let token = value.token().clone();
        if token.is_control() || token.is_mandatory() {
            self.fail_closed();
            return Err(ActivationPumpError::Intent);
        }
        let bytes = value.frame().wire_len();
        if token.is_reply() {
            return self.enqueue_reply(value, token, bytes);
        }
        let result = self.egress.try_push_data_with(bytes, || value);
        if result.is_err() {
            let _ = self
                .adapter
                .resolve_egress(token, EgressResolution::QueueRejected);
            self.fail_closed();
            return Err(ActivationPumpError::Backpressure);
        }
        if self
            .adapter
            .resolve_egress(token, EgressResolution::Queued)
            .is_err()
        {
            self.fail_closed();
            return Err(ActivationPumpError::TeardownRequired);
        }
        Ok(())
    }

    fn enqueue_reply(
        &mut self,
        value: AdapterEgress,
        token: sage_acp_core::EgressToken,
        bytes: usize,
    ) -> Result<(), ActivationPumpError> {
        let mut slot = Some(value);
        let is_small_rejected = token.reply_kind()
            == Some(sage_acp_core::HarnessReplyKind::Rejected)
            && bytes <= sage_core::limits::ERROR_REPLY_MAX_BYTES;
        let result = if is_small_rejected {
            self.egress
                .try_push_reply_error_with(bytes, || slot.take().expect("reply slot"))
        } else {
            self.egress
                .try_push_reply_with(bytes, || slot.take().expect("reply slot"))
        };
        if result.is_err() {
            let _ = self
                .adapter
                .resolve_egress(token.clone(), EgressResolution::QueueRejected);
            let rejected = slot.expect("rejected reply preserved");
            if !is_small_rejected
                && let Some(downgraded) = self.adapter.downgrade_reply(rejected.frame(), &token)
            {
                let err_token = downgraded.token().clone();
                let err_bytes = downgraded.frame().wire_len();
                if self
                    .egress
                    .try_push_reply_error_with(err_bytes, || downgraded)
                    .is_ok()
                {
                    let _ = self
                        .adapter
                        .resolve_egress(err_token, EgressResolution::Queued);
                    return Ok(());
                }
            }
            return Err(ActivationPumpError::Backpressure);
        }
        if self
            .adapter
            .resolve_egress(token, EgressResolution::Queued)
            .is_err()
        {
            self.fail_closed();
            return Err(ActivationPumpError::TeardownRequired);
        }
        Ok(())
    }

    pub(super) fn queues_empty(&self) -> bool {
        self.egress.data_usage().0 == 0
            && self.egress.control_usage().0 == 0
            && self.egress.reply_usage().0 == 0
    }
}
