use sage_acp_core::Prompt;
use sage_acp_core::{AdapterEgress, AdapterEvent, AdapterRuntimeError, OrAdapterError};

use super::super::PiRuntime;
use crate::Request;

#[derive(Default)]
pub(in crate::runtime) struct Steering {
    pending: Option<(String, u64)>,
    sent: bool,
}

impl PiRuntime {
    pub(in crate::runtime) fn begin_steer(
        &mut self,
        prompt: &Prompt,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.active_turn.is_none() || self.steering.pending.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let egress = self.send(Request::Steer, super::commands::prompt_fields(prompt)?)?;
        let request_id = egress.token().request_id().or_operation()?;
        let command_id = self.command_id(&egress)?;
        self.steering = Steering {
            pending: Some((command_id, request_id)),
            sent: true,
        };
        Ok(egress)
    }

    pub(super) fn steer_resolved(&mut self, command_id: &str, accepted: bool) -> AdapterEvent {
        match self.steering.pending.take() {
            Some((pending, request_id)) if pending == command_id => AdapterEvent::SteerResponse {
                request_id,
                accepted,
            },
            other => {
                self.steering.pending = other;
                AdapterEvent::IgnoredLate
            }
        }
    }

    pub(super) fn rollback_steer(&mut self, request_id: u64) {
        self.steering
            .pending
            .take_if(|(_, pending)| *pending == request_id);
    }

    pub(super) fn finish_steering(&mut self) -> Option<AdapterEgress> {
        std::mem::take(&mut self.steering)
            .sent
            .then(|| self.ask(Request::ClearQueue).ok())
            .flatten()
    }
}
