use serde_json::Value;

use super::super::{
    bridge::{BridgeEvent, FailedPending, Inbound},
    runtime_translate::auth_refusal_detail,
};
use super::{
    ActiveSdkSession, ActiveTurn, ClaudeSdkRuntime, SdkBridge, sdk_capabilities, sdk_frame,
};
use sage_acp_core::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressToken, ResourceMapper,
};
use sage_acp_protocol::{contract::RequiredText, intent::ExternalId};

fn conversation_missing(sdk: &Value) -> bool {
    sdk["type"] == "result"
        && sdk["errors"].as_array().is_some_and(|errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .any(|error| error.starts_with("No conversation found with session ID"))
        })
}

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
        let inbound = self
            .bridge()?
            .inbound(&sdk)
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let mut batch = AdapterBatchBuilder::new();
        let mut observed = self.translate_or_start(&mut batch, inbound, resources)?;
        if let Some(ended) = self.bridge()?.settled_turn_end() {
            observed |= self.translate(&mut batch, ended, resources)?;
        }
        let outlived = self.bridge()?.ask_outlived();
        if let Some(asked) = outlived.map_err(|_| AdapterRuntimeError::Frame)? {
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
            let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
            let id = self.session_identity(active.external_id.clone());
            self.started = Some(inbound);
            self.held
                .push_event(batch, AdapterEvent::TurnStarted { id })?;
            return Ok(true);
        }
        if inbound.started {
            inbound = self
                .bridge()?
                .decline()
                .map_err(|_| AdapterRuntimeError::Frame)?;
        }
        self.translate(batch, inbound, resources)
    }

    pub(super) fn adopt_turn_inner(
        &mut self,
        client_message_id: RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let inbound = self.started.take().ok_or(AdapterRuntimeError::Operation)?;
        if !self.harness_turn_admitted() {
            return Err(AdapterRuntimeError::Operation);
        }
        let seq = self
            .next_turn_seq
            .checked_add(1)
            .ok_or(AdapterRuntimeError::Operation)?;
        let client_request_id = seq.to_string();
        let external_turn_id = ExternalId::new("externalTurnId", format!("prompt-{seq}"))
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let native_mode = self.selected_mode.ok_or(AdapterRuntimeError::Operation)?;
        let prev_mode = self.selected_mode;
        self.next_turn_seq = seq;
        self.translator.begin_prompt(&client_request_id);
        self.bridge()?
            .adopt(client_request_id.clone())
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Operation)?;
        active.turn = Some(ActiveTurn {
            client_request_id,
            external_turn_id,
            client_message_id,
            cancel_written: false,
            native_mode,
            sanctioned_mode: None,
        });
        let _ = prev_mode;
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
        let mut observed = false;
        for event in std::mem::take(&mut self.deferred) {
            observed = true;
            self.held.push_event(batch, event)?;
        }
        for event in self.steering.answers(inbound.steers) {
            observed = true;
            self.held.push_event(batch, event)?;
        }
        self.answered(inbound.native, inbound.usage);
        for event in inbound.session {
            if let Some(active) = &self.active {
                let id = self.session_identity(active.external_id.clone());
                observed = true;
                self.held
                    .push_event(batch, AdapterEvent::Session { id, event })?;
            }
        }
        if !inbound.children.is_empty() {
            let mut out = Vec::new();
            let ids = super::delivery::turn_ids_of(
                &self.binding,
                self.epoch,
                &self.session_id,
                self.active.as_ref(),
            )?;
            for child in inbound.children {
                self.translator
                    .translate_child_event(child, &ids, resources, &mut out)?;
            }
            for event in out {
                observed = true;
                self.held.push_event(batch, event)?;
            }
        }
        for event in inbound.events {
            if self.handle_bridge_event(event, batch, resources, &mut observed)? {
                return Ok(true);
            }
        }
        for reply in inbound.replies {
            self.held.push_egress(batch, settling(&reply)?)?;
        }
        Ok(observed)
    }

    fn handle_bridge_event(
        &mut self,
        event: BridgeEvent,
        batch: &mut AdapterBatchBuilder,
        resources: &dyn ResourceMapper,
        observed: &mut bool,
    ) -> Result<bool, AdapterRuntimeError> {
        match event {
            BridgeEvent::Initialized { settings, commands } => {
                let _ = (&settings, &commands);
                let goal = self
                    .bridge
                    .as_ref()
                    .map(SdkBridge::goal_capabilities)
                    .unwrap_or_default();
                let mut capabilities = sdk_capabilities(
                    self.binding.harness_version(),
                    self.binding_is_characterised(),
                    goal,
                );
                capabilities.rewind.fork_at &= self.binding_is_characterised();
                self.capabilities = Some(capabilities.clone());
                *observed = true;
                self.held
                    .push_event(batch, AdapterEvent::Initialized { capabilities })?;
            }
            BridgeEvent::SessionReady { commands } => {
                let expected = self
                    .pending_session_open
                    .take()
                    .ok_or(AdapterRuntimeError::Frame)?;
                let external_str = self
                    .bridge
                    .as_ref()
                    .map(SdkBridge::session_id_str)
                    .ok_or(AdapterRuntimeError::Frame)?;
                let external_id = ExternalId::new("externalSessionId", external_str)
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                if expected.as_ref().is_some_and(|exp| exp != &external_id) {
                    return Err(AdapterRuntimeError::Frame);
                }
                let config = self
                    .bridge
                    .as_ref()
                    .and_then(SdkBridge::session_settings)
                    .ok_or(AdapterRuntimeError::Frame)?
                    .session_config()
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                self.active = Some(ActiveSdkSession {
                    external_id: external_id.clone(),
                    turn: None,
                    config,
                    commands: Default::default(),
                });
                self.apply_commands(commands)?;
                let id = self.session_identity(external_id);
                *observed = true;
                self.held
                    .push_event(batch, AdapterEvent::SessionReady { id, loaded: false })?;
            }
            BridgeEvent::CommandsUpdated(commands) => {
                self.apply_commands(commands)?;
            }
            BridgeEvent::ModeUpdated(mode) => {
                if self.apply_mode_updated(mode, batch)? {
                    *observed = true;
                    return Ok(true);
                }
            }
            BridgeEvent::ConfigUpdated(settings) => {
                if self.apply_config_updated(settings, batch)? {
                    *observed = true;
                    return Ok(true);
                }
            }
            BridgeEvent::PendingFailed { pending, message } => {
                let _ = message;
                match pending {
                    FailedPending::Mode | FailedPending::Option => {
                        self.pending_config = false;
                        return Err(AdapterRuntimeError::ConfigMutationRejected);
                    }
                    FailedPending::Initialize | FailedPending::Session => {
                        return Err(AdapterRuntimeError::Frame);
                    }
                }
            }
            BridgeEvent::AuthRequired { detail } => {
                self.refusal_detail = auth_refusal_detail(&detail);
                if self.pending_session_open.take().is_some() {
                    return Err(AdapterRuntimeError::SignInRequired);
                }
            }
            BridgeEvent::RateLimitWindow {
                limit_reached,
                window,
            } => {
                self.usage.upsert_window(limit_reached, window);
            }
            ev @ (BridgeEvent::ToolInputStart { .. }
            | BridgeEvent::ToolInputDelta { .. }
            | BridgeEvent::ToolInputStop { .. }) => self.handle_artifact_stream_event(ev),
            BridgeEvent::TurnEnd {
                client_request_id,
                outcome,
            } => {
                self.artifact_stream.clear();
                let active_turn_matches = self
                    .active
                    .as_ref()
                    .and_then(|a| a.turn.as_ref())
                    .is_some_and(|t| t.client_request_id == client_request_id);
                if !active_turn_matches {
                    return Err(AdapterRuntimeError::Frame);
                }
                let mut out = Vec::new();
                let ids = super::delivery::turn_ids_of(
                    &self.binding,
                    self.epoch,
                    &self.session_id,
                    self.active.as_ref(),
                )?;
                let refusal = self
                    .translator
                    .translate_turn_end(outcome, &ids, resources, &mut out)?;
                if let Some(refusal) = refusal {
                    if let Some(active) = self.active.as_mut() {
                        active.turn = None;
                    }
                    self.deferred.clear();
                    self.refusal_detail = Some(refusal);
                    return Err(AdapterRuntimeError::SignInRequired);
                }
                for ev in out {
                    *observed = true;
                    self.held.push_event(batch, ev)?;
                }
                if let Some(active) = self.active.as_mut() {
                    active.turn = None;
                }
            }
            turn_event => {
                let mut out = Vec::new();
                let ids = super::delivery::turn_ids_of(
                    &self.binding,
                    self.epoch,
                    &self.session_id,
                    self.active.as_ref(),
                )?;
                match turn_event {
                    BridgeEvent::Text {
                        item_id,
                        text,
                        complete,
                    } => {
                        self.translator
                            .translate_text(item_id, text, complete, &ids, &mut out)?;
                    }
                    BridgeEvent::Thought {
                        text,
                        estimated_tokens,
                    } => {
                        self.translator.translate_thought(
                            text,
                            estimated_tokens,
                            &ids,
                            &mut out,
                        )?;
                    }
                    BridgeEvent::CompactionNotice => {
                        self.translator.translate_compaction(&ids, &mut out)?;
                    }
                    BridgeEvent::Plan(entries) => {
                        self.translator.translate_plan(entries, &ids, &mut out)?;
                    }
                    BridgeEvent::ToolStart {
                        id,
                        name,
                        input,
                        display_title,
                        asked_again,
                    } => self.translator.translate_tool_start(
                        super::super::runtime_translate::turn::ToolStartInput {
                            id,
                            name,
                            input,
                            display_title,
                            asked_again,
                        },
                        &ids,
                        resources,
                        &mut out,
                    )?,
                    BridgeEvent::ToolRunning { id } => {
                        self.translator.tool_running_update(&id, &ids, &mut out)?
                    }
                    BridgeEvent::ToolProgress {
                        id,
                        output,
                        progress,
                    } => self
                        .translator
                        .translate_tool_progress(&id, output, progress, &ids, &mut out)?,
                    BridgeEvent::ToolFinish(finish) => self
                        .translator
                        .translate_tool_finish(*finish, &ids, resources, &mut out)?,
                    BridgeEvent::PermissionAsk(ask) => {
                        self.translator.translate_permission_ask(
                            *ask,
                            &ids,
                            &mut self.denials,
                            &mut self.next_denial_sequence,
                            resources,
                            &mut out,
                        )?;
                    }
                    BridgeEvent::PermissionWithdrawn(withdrawal) => {
                        self.translator.resolve_withdrawn(
                            &withdrawal,
                            &ids,
                            &mut self.denials,
                            resources,
                            &mut out,
                        )?;
                    }
                    BridgeEvent::Usage { used, size } => {
                        self.translator
                            .translate_usage(used, size, &ids, &mut out)?;
                    }
                    BridgeEvent::TurnSpend(spend) => {
                        self.translator
                            .translate_turn_spend(spend, &ids, &mut out)?;
                    }
                    _ => unreachable!(),
                }
                for ev in out {
                    *observed = true;
                    self.held.push_event(batch, ev)?;
                }
            }
        }
        Ok(false)
    }
}

pub(super) fn settling(sdk: &Value) -> Result<AdapterEgress, AdapterRuntimeError> {
    Ok(AdapterEgress::new(sdk_frame(sdk)?, EgressToken::settling()))
}
