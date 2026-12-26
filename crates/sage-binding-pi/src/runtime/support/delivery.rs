use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken, OrAdapterError,
    OutboundFrame,
};

use super::super::{DenyStage, PiRuntime};
use crate::Request;

impl PiRuntime {
    pub(in crate::runtime) fn rollback(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        let reservation = self.reservations.remove(&id).or_egress_intent()?;
        self.translator
            .reject_before_write(&reservation.command_id)?;
        match reservation.request {
            Request::State | Request::Models if !self.initialized => self.staged_initialize = None,
            Request::Commands => self.commands_pending = false,
            Request::Prompt | Request::Compact => self.active_turn = None,
            Request::Steer => self.rollback_steer(id),
            Request::ThinkingLevels => self.thinking_request = None,
            request if request.is_native() => {
                self.native_pending = None;
                self.fork_step_dropped(&reservation.command_id);
            }
            _ => {}
        }
        Ok(())
    }

    pub(in crate::runtime) fn resolve_request(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let id = token.request_id().or_egress_intent()?;
        match resolution {
            EgressResolution::QueueRejected | EgressResolution::WriteZeroBytes => {
                self.rollback(id)?;
            }
            EgressResolution::Queued => {
                self.reservations.get_mut(&id).or_egress_intent()?.queued = true;
            }
            EgressResolution::Written => {
                let reservation = self.reservations.get(&id).filter(|sent| sent.queued);
                let reservation = reservation.or_egress_intent()?;
                if reservation.request.starts_turn() {
                    self.translator
                        .mark_prompt_written(&reservation.command_id)?;
                }
                self.reservations.remove(&id);
            }
            EgressResolution::DeliveryUnknown => {
                let command_id = self.reservations.remove(&id).or_egress_intent()?.command_id;
                self.native_pending
                    .take_if(|pending| *pending == command_id);
                self.fork_step_dropped(&command_id);
                self.staged_initialize = None;
                self.poisoned = true;
            }
        }
        Ok(())
    }

    pub(in crate::runtime) fn snapshot(&self) -> sage_acp_protocol::intent::CapabilitySnapshotV1 {
        let mut snapshot = super::capabilities(
            self.available_models.len() as u16,
            self.model_session_config()
                .map_or(0, |config| config.config_options.as_slice().len() as u16),
        );

        snapshot.permission_reject_reason = self.bridge.is_some();
        snapshot
    }

    pub(super) fn mandatory_abort(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let deny = self.deny.as_ref().or_teardown()?;
        if !deny.command_id.is_empty() {
            return Ok(None);
        }
        let outbound = self
            .translator
            .begin(Request::Abort, serde_json::Value::Null)
            .or_teardown()?;
        self.translator.latch_authority_denial();
        let frame = OutboundFrame::new(outbound.line.into_bytes()).or_teardown()?;
        let deny = self.deny.as_mut().or_teardown()?;
        deny.command_id = outbound.command_id;
        Ok(Some(AdapterEgress::new(
            frame,
            EgressToken::mandatory_deny(deny.request_id.clone(), false),
        )))
    }

    pub(crate) fn commit_deny(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        let (request, replay) = token.deny_request().or_egress_intent()?;
        if replay {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        let deny = self.deny.as_mut().or_egress_intent()?;
        if deny.request_id.as_str() != request {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        match deny.stage {
            DenyStage::Prepared => deny.stage = DenyStage::Committed,
            DenyStage::Committed | DenyStage::Queued | DenyStage::Written => {}
        }
        Ok(())
    }

    pub(crate) fn resolve_deny(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let (request, replay) = token.deny_request().or_egress_intent()?;
        if replay {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        if resolution.is_undelivered() {
            self.poison();
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let deny = self.deny.as_mut().or_egress_intent()?;
        if deny.request_id.as_str() != request {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        match (deny.stage, resolution) {
            (DenyStage::Committed, EgressResolution::Queued) => deny.stage = DenyStage::Queued,
            (DenyStage::Queued, EgressResolution::Written) if deny.releases => self.deny = None,
            (DenyStage::Queued, EgressResolution::Written) => deny.stage = DenyStage::Written,
            (DenyStage::Queued, EgressResolution::Queued)
            | (DenyStage::Written, EgressResolution::Written) => {}
            _ => return Err(AdapterRuntimeError::EgressIntent),
        }
        Ok(())
    }

    pub(super) fn poison(&mut self) {
        self.poisoned = true;
        self.staged_initialize = None;
        self.artifact_stream.clear();
    }

    pub(super) fn batch_failure(
        &mut self,
        error: AdapterRuntimeError,
        mandatory: bool,
        staged_id: Option<u64>,
    ) -> AdapterRuntimeError {
        if let Some(id) = staged_id {
            let _ = self.rollback(id);
        }
        if mandatory {
            self.poison();
            AdapterRuntimeError::MandatoryDenyTeardown
        } else {
            error
        }
    }
}
