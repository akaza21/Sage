use super::super::{
    AdmittedClaudeSdkBinding,
    runtime_translate::{
        TurnIds,
        permissions::{DenialState, PermissionReply},
    },
};
use super::{
    ActiveSdkSession, ClaudeSdkRuntime, DeliveryUnknown, InflightOutcome, MAX_OPEN_DELIVERIES,
    Sent, oversize::NoResources, sdk_frame,
};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId},
    lifecycle::ToolState,
};

pub(super) fn turn_ids_of<'a>(
    binding: &AdmittedClaudeSdkBinding,
    epoch: RuntimeEpoch,
    session_id: &'a SageAgentSessionId,
    active: Option<&'a ActiveSdkSession>,
) -> Result<TurnIds<'a>, AdapterRuntimeError> {
    let active = active.ok_or(AdapterRuntimeError::Frame)?;
    Ok(TurnIds {
        binding_digest: binding.binding_digest(),
        runtime_epoch: epoch,
        session_id,
        external_session_id: &active.external_id,
        turn: active
            .turn
            .as_ref()
            .map(|turn| (&turn.external_turn_id, &turn.client_message_id)),
    })
}

impl ClaudeSdkRuntime {
    pub(super) fn push_inflight(
        &mut self,
        token: EgressToken,
        sent: Sent,
        outcome: InflightOutcome,
    ) {
        if self.sent.len() < MAX_OPEN_DELIVERIES {
            self.sent.push(super::InflightEgress {
                token,
                sent,
                outcome,
            });
        } else if let Some(bridge) = self.bridge.as_mut() {
            bridge.delivered(&sent);
        }
    }

    pub(super) fn settle_sent(&mut self, token: &EgressToken, resolution: EgressResolution) {
        let Some(index) = self.sent.iter().position(|open| open.token == *token) else {
            return;
        };
        let reject = matches!(
            resolution,
            EgressResolution::QueueRejected | EgressResolution::WriteZeroBytes
        );
        if reject || resolution == EgressResolution::Written {
            let entry = self.sent.swap_remove(index);
            if reject {
                self.undo_inflight(entry.outcome);
                if let Some(bridge) = self.bridge.as_mut() {
                    bridge.undo(&entry.sent);
                }
            } else if let Some(bridge) = self.bridge.as_mut() {
                bridge.delivered(&entry.sent);
            }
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
                self.translator.reject_prompt();
                self.deferred.clear();
                self.selected_mode = prev_mode;
            }
            InflightOutcome::Config { prev_mode } => {
                self.pending_config = false;
                if let Some(prev) = prev_mode {
                    self.selected_mode = Some(prev);
                }
            }
            InflightOutcome::Initialize | InflightOutcome::Cancel | InflightOutcome::Other => {}
        }
    }

    pub(super) fn commit_mandatory_egress_inner(
        &mut self,
        token: &EgressToken,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.cancelled_permission_request() {
            let tool_id = self
                .denials
                .get(request_id)
                .filter(|record| record.state == DenialState::Pending)
                .map(|record| record.tool_id.clone())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
            let identity = turn_ids_of(
                &self.binding,
                self.epoch,
                &self.session_id,
                self.active.as_ref(),
            )
            .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)?;
            let events = self
                .translator
                .settle_tool_permission(
                    &tool_id,
                    ToolState::Cancelled,
                    "Permission cancelled",
                    &identity,
                    &NoResources,
                )
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)?;
            self.deferred.extend(
                events
                    .into_iter()
                    .filter(|event| matches!(event, sage_acp_core::AdapterEvent::Item { .. })),
            );
            if let Some(record) = self.denials.get_mut(request_id) {
                record.reply = PermissionReply::Cancelled;
                record.state = DenialState::Committed;
            }
            return Ok(());
        }
        let Some((request_id, replay)) = token.deny_request() else {
            return Err(AdapterRuntimeError::EgressIntent);
        };
        if replay {
            return self
                .denials
                .get(request_id)
                .is_some_and(|record| record.state == DenialState::Written)
                .then_some(())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let (state, tool_id) = self
            .denials
            .get(request_id)
            .map(|record| (record.state, record.tool_id.clone()))
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        if state == DenialState::Pending {
            let identity = turn_ids_of(
                &self.binding,
                self.epoch,
                &self.session_id,
                self.active.as_ref(),
            )
            .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)?;
            let events = self
                .translator
                .settle_tool_permission(
                    &tool_id,
                    ToolState::Declined,
                    "Permission declined",
                    &identity,
                    &NoResources,
                )
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)?;
            self.deferred.extend(
                events
                    .into_iter()
                    .filter(|event| matches!(event, sage_acp_core::AdapterEvent::Item { .. })),
            );
            if let Some(record) = self.denials.get_mut(request_id) {
                record.state = DenialState::Committed;
            }
        }
        self.denials
            .get(request_id)
            .is_some_and(|record| {
                matches!(
                    record.state,
                    DenialState::Committed | DenialState::Queued | DenialState::Written
                )
            })
            .then_some(())
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)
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
        if let Some(request_id) = token.request_id() {
            if self.delivery_unknown.is_some()
                || !self.sent.iter().any(|entry| entry.token == token)
            {
                return Err(AdapterRuntimeError::EgressIntent);
            }
            self.settle_sent(&token, resolution);
            if resolution == EgressResolution::DeliveryUnknown {
                self.delivery_unknown = Some(DeliveryUnknown::Request(request_id));
            }
            return Ok(());
        }
        if token.is_notification() {
            if token.is_cancel()
                && resolution == EgressResolution::Written
                && let Some(turn) = self.active.as_mut().and_then(|active| active.turn.as_mut())
            {
                turn.cancel_written = true;
            }
            self.settle_sent(&token, resolution);
            if resolution == EgressResolution::DeliveryUnknown {
                self.delivery_unknown = Some(DeliveryUnknown::Notification);
            }
            return Ok(());
        }
        if let Some(request_id) = token.allow_request() {
            if matches!(
                resolution,
                EgressResolution::QueueRejected
                    | EgressResolution::WriteZeroBytes
                    | EgressResolution::DeliveryUnknown
            ) {
                return Err(AdapterRuntimeError::EgressIntent);
            }
            let record = self
                .denials
                .get_mut(request_id)
                .filter(|record| {
                    matches!(
                        record.reply,
                        PermissionReply::AllowOnce | PermissionReply::AllowAlways
                    )
                })
                .ok_or(AdapterRuntimeError::EgressIntent)?;
            record.state = match (resolution, record.state) {
                (EgressResolution::Queued, DenialState::Pending | DenialState::Queued) => {
                    DenialState::Queued
                }
                (EgressResolution::Written, DenialState::Queued | DenialState::Written) => {
                    DenialState::Written
                }
                _ => return Err(AdapterRuntimeError::EgressIntent),
            };
            self.settle_sent(&token, resolution);
            return Ok(());
        }
        if let Some(request_id) = token.cancelled_permission_request() {
            if matches!(
                resolution,
                EgressResolution::QueueRejected
                    | EgressResolution::WriteZeroBytes
                    | EgressResolution::DeliveryUnknown
            ) {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
            let record = self
                .denials
                .get_mut(request_id)
                .filter(|record| record.reply == PermissionReply::Cancelled)
                .ok_or(AdapterRuntimeError::EgressIntent)?;
            record.state = match (resolution, record.state) {
                (EgressResolution::Queued, DenialState::Committed | DenialState::Queued) => {
                    DenialState::Queued
                }
                (EgressResolution::Written, DenialState::Queued | DenialState::Written) => {
                    DenialState::Written
                }
                _ => return Err(AdapterRuntimeError::EgressIntent),
            };
            self.settle_sent(&token, resolution);
            return Ok(());
        }
        let Some((request_id, replay)) = token.deny_request() else {
            return Err(AdapterRuntimeError::EgressIntent);
        };
        if matches!(
            resolution,
            EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown
        ) {
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        if replay {
            return self
                .denials
                .get(request_id)
                .is_some_and(|record| record.state == DenialState::Written)
                .then_some(())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let record = self
            .denials
            .get_mut(request_id)
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        record.state = match (resolution, record.state) {
            (EgressResolution::Queued, DenialState::Committed | DenialState::Queued) => {
                DenialState::Queued
            }
            (EgressResolution::Queued, DenialState::Written) => DenialState::Written,
            (EgressResolution::Written, DenialState::Queued | DenialState::Written) => {
                DenialState::Written
            }
            _ => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
        };
        self.settle_sent(&token, resolution);
        Ok(())
    }

    pub(super) fn ingest_delivered(
        &mut self,
        resources: &dyn sage_acp_core::ResourceMapper,
    ) -> Result<Option<sage_acp_core::AdapterBatch>, AdapterRuntimeError> {
        let rows = self.bridge()?.take_delivered();
        let ended = self.bridge()?.settled_turn_end();
        if rows.is_none() && ended.is_none() {
            return Ok(None);
        }
        let mut batch = sage_acp_core::AdapterBatchBuilder::new();
        let mut observed = false;
        for inbound in [rows, ended].into_iter().flatten() {
            observed |= self.translate(&mut batch, inbound, resources)?;
        }
        if !observed {
            self.held
                .push_event(&mut batch, sage_acp_core::AdapterEvent::Absorbed)?;
        }
        Ok(Some(batch.finish()))
    }
}

pub(super) fn settling(sdk: &serde_json::Value) -> Result<AdapterEgress, AdapterRuntimeError> {
    Ok(AdapterEgress::new(sdk_frame(sdk)?, EgressToken::settling()))
}
