use std::sync::Arc;

use serde_json::Value;

use super::super::{
    bridge::{BridgeEvent, Inbound},
    runtime_translate::{auth_refusal_detail, conversation_missing},
};
use super::{ActiveSdkSession, ClaudeSdkRuntime, sdk_capabilities, sdk_frame};
use sage_acp_core::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressToken, OrAdapterError, ResourceMapper,
};
use sage_acp_protocol::{contract::RequiredText, intent::ExternalId};

impl ClaudeSdkRuntime {
    pub(super) fn ingest_sdk(
        &mut self,
        sdk: Value,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.started.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        if self.active.is_none() && conversation_missing(&sdk) {
            return Err(AdapterRuntimeError::SessionNotFound);
        }
        self.log_init_tool_roster(&sdk);
        let inbound = self.bridge()?.inbound(&sdk).or_frame()?;
        let mut batch = AdapterBatchBuilder::new();
        let mut observed = self.translate_or_start(&mut batch, inbound, resources)?;
        if let Some(ended) = self.bridge()?.settled_turn_end() {
            observed |= self.translate(&mut batch, ended, resources)?;
        }
        let outlived = self.bridge()?.ask_outlived();
        if let Some(asked) = outlived.or_frame()? {
            observed |= self.translate_or_start(&mut batch, asked, resources)?;
        }
        if !observed {
            self.held.push_event(&mut batch, AdapterEvent::Absorbed)?;
        }
        Ok(batch.finish())
    }

    fn translate_or_start(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        mut inbound: Inbound,
        resources: &dyn ResourceMapper,
    ) -> Result<bool, AdapterRuntimeError> {
        if inbound.started && self.harness_turn_admitted() {
            let active = self.active.as_ref().or_frame()?;
            let id = self.session_identity(active.external_id.clone());
            self.started = Some(inbound);
            self.held
                .push_event(batch, AdapterEvent::TurnStarted { id })?;
            return Ok(true);
        }
        if inbound.started {
            inbound = self.bridge()?.decline().or_frame()?;
        }
        self.translate(batch, inbound, resources)
    }

    pub(super) fn adopt_turn_inner(
        &mut self,
        client_message_id: RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let inbound = self.started.take().or_operation()?;
        if !self.harness_turn_admitted() {
            return Err(AdapterRuntimeError::Operation);
        }
        let native_mode = self.admitted_current_mode().or_operation()?;
        let turn = self.next_turn(client_message_id, native_mode)?;
        self.bridge()?
            .adopt(turn.client_request_id.clone())
            .or_operation()?;
        self.open_turn(turn)?;
        let mut batch = AdapterBatchBuilder::new();
        if !self.translate(&mut batch, inbound, resources)? {
            self.held.push_event(&mut batch, AdapterEvent::Absorbed)?;
        }
        Ok(batch.finish())
    }

    pub(super) fn translate(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        inbound: Inbound,
        resources: &dyn ResourceMapper,
    ) -> Result<bool, AdapterRuntimeError> {
        let mut out = std::mem::take(&mut self.deferred);
        out.extend(self.steering.answers(inbound.steers));
        self.answered(inbound.native, inbound.usage);
        if let Some(active) = &self.active {
            out.extend(inbound.session.into_iter().map(|event| {
                let id = self.session_identity(active.external_id.clone());
                AdapterEvent::Session { id, event }
            }));
        }
        if !inbound.children.is_empty() {
            let mut turn = self.turn(resources)?;
            for (key, child) in inbound.children {
                self.translator
                    .translate_child_event(&key, child, &mut turn)?;
            }
            out.append(&mut turn.out);
        }
        for event in inbound.events {
            if let Some(mode) = self.bridge_event(event, resources, &mut out)? {
                self.held.push_all_events(batch, out)?;
                self.push_mode_violation(&mode, batch)?;
                return Ok(true);
            }
        }
        let observed = !out.is_empty();
        self.held.push_all_events(batch, out)?;
        for reply in inbound.replies {
            self.held.push_egress(batch, settling(&reply)?)?;
        }
        Ok(observed)
    }

    fn bridge_event(
        &mut self,
        event: BridgeEvent,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<Option<String>, AdapterRuntimeError> {
        match event {
            BridgeEvent::Initialized => {
                let characterised = self.binding_is_characterised();
                let goal = self.goal_capabilities();
                let mut capabilities =
                    sdk_capabilities(self.binding.harness_version(), characterised, goal);
                capabilities.rewind.fork_at &= characterised;
                self.capabilities = Some(capabilities.clone());
                out.push(AdapterEvent::Initialized { capabilities });
            }
            BridgeEvent::SessionReady(commands) => {
                let expected = self.pending_session_open.take().or_frame()?;
                let bridge = self.bridge.as_ref().or_frame()?;
                let external_id =
                    ExternalId::new("externalSessionId", bridge.session_id_str()).or_frame()?;
                if expected.is_some_and(|expected| expected != external_id) {
                    return Err(AdapterRuntimeError::Frame);
                }
                let settings = bridge.session_settings().or_frame()?;
                self.active = Some(ActiveSdkSession {
                    external_id: external_id.clone(),
                    turn: None,
                    config: settings.session_config().or_frame()?,
                    commands: Default::default(),
                });
                self.apply_commands(commands)?;
                let id = self.session_identity(external_id);
                out.push(AdapterEvent::SessionReady { id, loaded: false });
            }
            BridgeEvent::CommandsUpdated(commands) => self.apply_commands(commands)?,
            BridgeEvent::ModeUpdated(mode) => return self.apply_mode_updated(&mode),
            BridgeEvent::ConfigUpdated(settings) => return self.apply_config_updated(&settings),
            BridgeEvent::ConfigRefused => {
                self.pending_config = false;
                return Err(AdapterRuntimeError::ConfigMutationRejected);
            }
            BridgeEvent::StartRefused => return Err(AdapterRuntimeError::Frame),
            BridgeEvent::AuthRequired { detail } => {
                self.refusal_detail = auth_refusal_detail(&detail);
                if self.pending_session_open.take().is_some() {
                    return Err(AdapterRuntimeError::SignInRequired);
                }
            }
            BridgeEvent::RateLimitWindow {
                limit_reached,
                window,
            } => self.usage.upsert_window(limit_reached, window),
            BridgeEvent::ToolInputStart { id, name } => {
                self.artifact_stream.start_tool(&id, &name);
            }
            BridgeEvent::ToolInputDelta { id, partial_json } => {
                let artifacts = self.mcp.artifact_capability().map(Arc::as_ref);
                self.artifact_stream
                    .push_json_delta(&id, &partial_json, artifacts);
            }
            BridgeEvent::ToolInputStop { id } => {
                let artifacts = self.mcp.artifact_capability().map(Arc::as_ref);
                self.artifact_stream.finish_tool(&id, artifacts);
            }
            BridgeEvent::TurnEnd {
                client_request_id,
                outcome,
            } => {
                self.artifact_stream.clear();
                let mut turn = self.turn(resources)?;
                let active = self.active.as_mut().or_frame()?;
                active
                    .turn
                    .take_if(|turn| turn.client_request_id == client_request_id)
                    .or_frame()?;
                let refusal = self.translator.translate_turn_end(outcome, &mut turn)?;
                if refusal.is_some() {
                    self.refusal_detail = refusal;
                    return Err(AdapterRuntimeError::SignInRequired);
                }
                out.append(&mut turn.out);
            }
            event => {
                let mut turn = self.turn(resources)?;
                self.translator.translate(event, &mut turn)?;
                out.append(&mut turn.out);
            }
        }
        Ok(None)
    }
}

pub(super) fn settling(sdk: &Value) -> Result<AdapterEgress, AdapterRuntimeError> {
    Ok(AdapterEgress::new(sdk_frame(sdk)?, EgressToken::settling()))
}
