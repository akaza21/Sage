use serde_json::Value;

use super::super::{
    bridge::BridgeCommand,
    runtime_translate::{
        Turn,
        permissions::{DenialState, PermissionReply},
    },
};
use super::{
    ClaudeSdkRuntime, InflightEgress, InflightOutcome, MAX_OPEN_DELIVERIES, SdkBridge,
    oversize::NoResources, sdk_frame,
};
use sage_acp_core::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, EgressToken, OrAdapterError, ResourceMapper,
};
use sage_acp_protocol::lifecycle::ToolState;

impl ClaudeSdkRuntime {
    pub(super) fn turn<'a>(
        &self,
        resources: &'a dyn ResourceMapper,
    ) -> Result<Turn<'a>, AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        let mut id = self.session_identity(active.external_id.clone());
        if let Some(turn) = &active.turn {
            id.turn_id = Some(turn.external_turn_id.clone());
            id.turn_client_message_id = Some(turn.client_message_id.clone());
        }
        Ok(Turn {
            id,
            resources,
            out: Vec::new(),
        })
    }

    pub(super) fn request(
        &mut self,
        sdk: &Value,
        outcome: InflightOutcome,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let id = self
            .next_egress_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .or_operation()?;
        let egress = self.egress(sdk, EgressToken::request(id), outcome)?;
        self.next_egress_id = id;
        Ok(egress)
    }

    pub(super) fn egress(
        &mut self,
        sdk: &Value,
        token: EgressToken,
        outcome: InflightOutcome,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let sent = SdkBridge::sent(sdk).or_frame()?;
        let bridge = self.bridge.as_mut().or_operation()?;
        let frame = sdk_frame(sdk).inspect_err(|_| bridge.undo(&sent))?;
        if self.sent.len() < MAX_OPEN_DELIVERIES {
            self.sent.push(InflightEgress {
                token: token.clone(),
                sent,
                outcome,
            });
        } else {
            bridge.delivered(&sent);
        }
        Ok(AdapterEgress::new(frame, token))
    }

    pub(super) fn cancel_egress(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        let cancel = self.bridge()?.outbound(BridgeCommand::Cancel);
        let token = EgressToken::cancel_notification();
        self.egress(&cancel.or_operation()?, token, InflightOutcome::Other)
    }

    pub(super) fn settle_sent(&mut self, token: &EgressToken, resolution: EgressResolution) {
        let Some(index) = self.sent.iter().position(|open| open.token == *token) else {
            return;
        };
        let unsent = resolution.is_unsent();
        if !unsent && resolution != EgressResolution::Written {
            return;
        }
        let InflightEgress { sent, outcome, .. } = self.sent.swap_remove(index);
        if unsent {
            self.undo_inflight(outcome);
        }
        match self.bridge.as_mut() {
            Some(bridge) if unsent => bridge.undo(&sent),
            Some(bridge) => bridge.delivered(&sent),
            None => {}
        }
    }

    fn undo_inflight(&mut self, outcome: InflightOutcome) {
        match outcome {
            InflightOutcome::Session => {
                self.pending_session_open = None;
            }
            InflightOutcome::Prompt { prev_mode } => {
                if let Some(active) = self.active.as_mut() {
                    active.turn = None;
                }
                self.translator.start_over(None);
                self.deferred.clear();
                self.selected_mode = prev_mode;
            }
            InflightOutcome::Config { prev_mode } => {
                self.pending_config = false;
                self.selected_mode = prev_mode.or(self.selected_mode);
            }
            InflightOutcome::Initialize | InflightOutcome::Other => {}
        }
    }

    pub(super) fn commit_mandatory_egress_inner(
        &mut self,
        token: &EgressToken,
    ) -> Result<(), AdapterRuntimeError> {
        let cancelled = token.cancelled_permission_request();
        let (request_id, replay) = cancelled
            .map(|id| (id, false))
            .or(token.deny_request())
            .or_egress_intent()?;
        let record = self.translator.denials.get(request_id).or_teardown()?;
        if record.state != DenialState::Pending || replay {
            let refused = cancelled.is_none() && (!replay || record.state == DenialState::Written);
            return refused.then_some(()).or_teardown();
        }
        let tool_id = record.tool_id.clone();
        let (state, message) = match cancelled {
            Some(_) => (ToolState::Cancelled, "Permission cancelled"),
            None => (ToolState::Declined, "Permission declined"),
        };
        let mut turn = self.turn(&NoResources).or_teardown()?;
        self.translator
            .settle_tool_permission(&tool_id, state, message, &mut turn)
            .or_teardown()?;
        turn.out
            .retain(|event| matches!(event, AdapterEvent::Item { .. }));
        self.deferred.append(&mut turn.out);
        if let Some(record) = self.translator.denials.get_mut(request_id) {
            record.state = DenialState::Committed;
            if cancelled.is_some() {
                record.reply = PermissionReply::Cancelled;
            }
        }
        Ok(())
    }

    pub(super) fn resolve_egress_inner(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if self
            .steering
            .resolve(&token, resolution, self.bridge.as_mut())
        {
            return Ok(());
        }
        if token.request_id().is_some() || token.is_notification() {
            if token.request_id().is_some()
                && (self.delivery_unknown || !self.sent.iter().any(|open| open.token == token))
            {
                return Err(AdapterRuntimeError::EgressIntent);
            }
            self.settle_sent(&token, resolution);
            self.delivery_unknown |= resolution == EgressResolution::DeliveryUnknown;
            return Ok(());
        }
        self.resolve_answer(&token, resolution)?;
        self.settle_sent(&token, resolution);
        Ok(())
    }

    fn resolve_answer(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        use DenialState::{Committed, Pending, Queued, Written};
        let allowed = token.allow_request();
        let cancelled = token.cancelled_permission_request();
        let denied = token.deny_request();
        let (request_id, replay) = allowed
            .or(cancelled)
            .map(|id| (id, false))
            .or(denied)
            .or_egress_intent()?;
        if allowed.is_none() && resolution.is_undelivered() {
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let refused = if denied.is_some() {
            AdapterRuntimeError::MandatoryDenyTeardown
        } else {
            AdapterRuntimeError::EgressIntent
        };
        let record = self.translator.denials.get_mut(request_id);
        let record = record.or_adapter_error(refused)?;
        let answers = match record.reply {
            _ if denied.is_some() => true,
            PermissionReply::AllowOnce | PermissionReply::AllowAlways => allowed.is_some(),
            PermissionReply::Cancelled => cancelled.is_some(),
            PermissionReply::Deny => false,
        };
        let first = if allowed.is_some() {
            Pending
        } else {
            Committed
        };
        record.state = match (resolution, record.state) {
            _ if !answers => return Err(refused),
            (_, Written) if replay => Written,
            _ if replay => return Err(refused),
            (EgressResolution::Queued, state) if state == first || state == Queued => Queued,
            (EgressResolution::Queued, Written) if denied.is_some() => Written,
            (EgressResolution::Written, Queued | Written) => Written,
            _ => return Err(refused),
        };
        Ok(())
    }

    pub(super) fn ingest_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let rows = self.bridge()?.take_delivered();
        let ended = self.bridge()?.settled_turn_end();
        if rows.is_none() && ended.is_none() {
            return Ok(None);
        }
        let mut batch = AdapterBatchBuilder::new();
        let mut observed = false;
        for inbound in [rows, ended].into_iter().flatten() {
            observed |= self.translate(&mut batch, inbound, resources)?;
        }
        if !observed {
            self.held.push_event(&mut batch, AdapterEvent::Absorbed)?;
        }
        Ok(Some(batch.finish()))
    }
}
