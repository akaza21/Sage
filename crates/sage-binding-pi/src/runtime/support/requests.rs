use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressToken, OutboundFrame};
use sage_core::limits::LIMITS;
use serde_json::Value;

use super::super::{PiRuntime, Reservation};
use crate::{Outbound, Request};

impl PiRuntime {
    pub(in crate::runtime) fn ask(
        &mut self,
        request: Request,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.send(request, Value::Null)
    }

    pub(in crate::runtime) fn send(
        &mut self,
        request: Request,
        fields: Value,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let outbound = self.translator.begin(request, fields)?;
        self.reserve(outbound)
    }

    pub(in crate::runtime) fn begin_initialize(
        &mut self,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.initialized || self.staged_initialize.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let [state, models] = self.translator.begin_initialize()?;
        let egress = self.reserve(state)?;
        self.staged_initialize = Some(models);
        Ok(egress)
    }

    pub(in crate::runtime) fn reserve(
        &mut self,
        outbound: Outbound,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let command_id = outbound.command_id.clone();
        match self.frame(outbound) {
            Ok(egress) => Ok(egress),
            Err(error) => {
                self.translator.reject_before_write(&command_id)?;
                Err(error)
            }
        }
    }

    fn frame(&mut self, outbound: Outbound) -> Result<AdapterEgress, AdapterRuntimeError> {
        let Outbound {
            command_id,
            line,
            request,
        } = outbound;
        if self.fork.is_some() && !request.is_native() {
            return Err(AdapterRuntimeError::Operation);
        }
        if self.reservations.len() >= LIMITS.queues.outstanding_rpc_per_session as usize {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let frame = if request.starts_turn() {
            OutboundFrame::new_prompt(line.into_bytes())
        } else {
            OutboundFrame::new(line.into_bytes())
        }
        .map_err(|_| AdapterRuntimeError::Frame)?;
        let id = self.next_egress + 1;
        if id > i64::MAX as u64 {
            return Err(AdapterRuntimeError::Operation);
        }
        self.next_egress = id;
        let hydrates = self.initialized && request.reads_config();
        let token = if request == Request::Abort {
            EgressToken::cancel_request(id)
        } else if self.fork.is_some() {
            EgressToken::native_rpc_continuation(id)
        } else if hydrates {
            EgressToken::config_hydration(id)
        } else {
            EgressToken::request(id)
        };
        let reservation = Reservation {
            command_id,
            queued: hydrates
                || request.is_native()
                || request.is_setting()
                || request == Request::Commands,
            request,
        };
        self.reservations.insert(id, reservation);
        Ok(AdapterEgress::new(frame, token))
    }
}
