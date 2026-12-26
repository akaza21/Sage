use super::*;
use crate::adapter_pump::{ReplyRefused, queue_reply};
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
        let is_reply = egress.token().is_reply();
        let resolution = EgressResolution::from(transport.write(egress.frame()));
        let resolved = self.adapter.resolve_egress(egress.into_token(), resolution);
        if resolution == EgressResolution::DeliveryUnknown {
            self.fail_closed();
            return Ok(ActivationFlush::DeliveryUnknown);
        }
        let written = resolution == EgressResolution::Written;
        let advanced = match resolved {
            Err(_) => Err(ActivationPumpError::TeardownRequired),
            Ok(()) if is_reply && self.phase != Phase::Initialized => Ok(()),
            Ok(()) if is_reply || written => self.advance_after_write(),
            Ok(()) => self.retry_zero_bytes(),
        };
        self.closing_on_error(advanced)?;
        Ok(if written {
            ActivationFlush::Written
        } else {
            ActivationFlush::RetriedZeroBytes
        })
    }

    pub(super) fn enqueue(&mut self, value: AdapterEgress) -> Result<(), ActivationPumpError> {
        let token = value.token().clone();
        if token.is_control() || token.is_mandatory() {
            return Err(ActivationPumpError::Intent);
        }
        if token.is_reply() {
            return queue_reply(&mut self.adapter, &mut self.egress, value).map_err(|refused| {
                match refused {
                    ReplyRefused::QueueFull => ActivationPumpError::Backpressure,
                    ReplyRefused::Unresolved => ActivationPumpError::TeardownRequired,
                }
            });
        }
        let bytes = value.frame().wire_len();
        if self.egress.try_push_data_with(bytes, || value).is_err() {
            let _ = self
                .adapter
                .resolve_egress(token, EgressResolution::QueueRejected);
            return Err(ActivationPumpError::Backpressure);
        }
        self.adapter
            .resolve_egress(token, EgressResolution::Queued)
            .map_err(|_| ActivationPumpError::TeardownRequired)
    }
}
