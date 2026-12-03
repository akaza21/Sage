use std::{collections::BTreeMap, sync::Arc};

use serde_json::Value;

pub(super) use super::bridge::Sent;
use super::{
    admission::AdmittedClaudeSdkBinding,
    bridge::{Inbound, SdkBridge},
    launch::SessionLaunch,
    runtime_translate::{SdkTranslator, TurnIds, permissions::DenialRecord},
};
use crate::acp::{
    bindings::{
        adapter::{
            AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity,
            AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, RefusalDetail,
            ResourceMapper,
        },
        claude::wire::decode_frame_with_catalog,
        runtime::LaunchableRuntime,
    },
    process::LaunchSpec,
    runtime::ActivationMode,
    slash_commands::CommandState,
    transport::{Frame, OutboundFrame},
};
pub(super) use config_mgmt::{
    ActiveSdkSession, ActiveTurn, DeliveryUnknown, InflightEgress, InflightOutcome,
};
pub(crate) use factory::ClaudeSdkRuntimeFactory;
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::{CapabilitySnapshotV1, ExternalId},
    session_config::{ConfigIntent, SessionConfig},
};

struct ClaudeSdkRuntime {
    bridge: Option<SdkBridge>,
    translator: SdkTranslator,
    capabilities: Option<CapabilitySnapshotV1>,
    active: Option<ActiveSdkSession>,
    denials: BTreeMap<String, DenialRecord>,
    next_denial_sequence: u64,
    next_egress_id: u64,
    next_turn_seq: u64,
    pending_session_open: Option<Option<ExternalId>>,
    pending_config: bool,
    selected_mode: Option<&'static str>,
    refusal_detail: Option<RefusalDetail>,
    deferred: Vec<AdapterEvent>,
    delivery_unknown: Option<DeliveryUnknown>,
    native: Option<crate::acp::goal::NativeRpcReply>,
    usage: Arc<sage_acp_protocol::usage::UsageCell>,
    sent: Vec<InflightEgress>,
    steering: Steering,
    /// What Claude Code reported for a turn it started on its own, held
    /// until Sage opens that turn. Sage reads nothing more meanwhile.
    started: Option<Inbound>,
    launch: Option<SessionLaunch>,
    binding: Arc<AdmittedClaudeSdkBinding>,
    root: Option<crate::project_registry::ProjectRootAuthority>,
    mcp: crate::acp::mcp::McpAdmission,
    artifact_stream: crate::acp::artifacts::ArtifactStreamTracker,
    /// Where Claude Code runs: it may name the files it rewinds relative to it.
    cwd: Option<std::path::PathBuf>,
    titles: super::title_request::ClaudeTitleState,
    epoch: RuntimeEpoch,
    session_id: SageAgentSessionId,
}

impl ClaudeSdkRuntime {
    fn bridge(&mut self) -> Result<&mut SdkBridge, AdapterRuntimeError> {
        self.bridge.as_mut().ok_or(AdapterRuntimeError::Operation)
    }

    pub(super) fn binding_is_characterised(&self) -> bool {
        self.binding.characterisation().runs_tested_features()
    }

    pub(super) fn require_capability(
        &self,
        select: impl FnOnce(&CapabilitySnapshotV1) -> bool,
    ) -> Result<(), AdapterRuntimeError> {
        self.capabilities
            .as_ref()
            .filter(|capabilities| select(capabilities))
            .map(|_| ())
            .ok_or(AdapterRuntimeError::UnsupportedCommand)
    }

    pub(super) fn reserve_request_id(&mut self) -> Result<u64, AdapterRuntimeError> {
        let next = self
            .next_egress_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or(AdapterRuntimeError::Operation)?;
        self.next_egress_id = next;
        Ok(next)
    }

    pub(super) fn has_open_turn(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.turn.is_some())
    }

    pub(super) fn handle_artifact_stream_event(&mut self, event: super::bridge::BridgeEvent) {
        let capability = self.mcp.artifact_capability().map(Arc::as_ref);
        match event {
            super::bridge::BridgeEvent::ToolInputStart { id, name } => {
                self.artifact_stream.start_tool(&id, &name);
            }
            super::bridge::BridgeEvent::ToolInputDelta { id, partial_json } => {
                self.artifact_stream
                    .push_json_delta(&id, &partial_json, capability);
            }
            super::bridge::BridgeEvent::ToolInputStop { id } => {
                self.artifact_stream.finish_tool(&id, capability);
            }
            _ => {}
        }
    }

    pub(super) fn harness_turn_admitted(&self) -> bool {
        self.delivery_unknown.is_none()
            && !self.pending_config
            && self.active.as_ref().is_some_and(|active| {
                active.turn.is_none()
                    && self
                        .selected_mode
                        .is_some_and(|mode| active.config.in_mode(mode))
            })
    }

    pub(super) fn session_identity(&self, external_id: ExternalId) -> AdapterIdentity {
        AdapterIdentity {
            binding_digest: self.binding.binding_digest(),
            runtime_epoch: self.epoch,
            session_id: self.session_id.clone(),
            external_id,
            turn_id: None,
            turn_client_message_id: None,
        }
    }
}

/// Deliveries the pump settles before more egress; beyond this, undelivered
/// frames are not undone (the pump fails the session on such writes anyway).
const MAX_OPEN_DELIVERIES: usize = 64;

fn sdk_frame(value: &Value) -> Result<OutboundFrame, AdapterRuntimeError> {
    let bytes = serde_json::to_vec(value).map_err(|_| AdapterRuntimeError::Frame)?;
    // A user message carries the prompt's images and files, so it takes the
    // prompt frame bound, as the ACP `session/prompt` it came from did.
    if value.get("type").and_then(Value::as_str) == Some("user") {
        OutboundFrame::new_prompt(bytes)
    } else {
        OutboundFrame::new(bytes)
    }
    .map_err(|_| AdapterRuntimeError::Frame)
}

impl LaunchableRuntime for ClaudeSdkRuntime {
    fn bind_activation(&mut self, mode: &ActivationMode) {
        let Some(launch) = SessionLaunch::from_mode(mode) else {
            return;
        };
        self.bridge = Some(SdkBridge::new(
            launch.session_id.clone(),
            launch.model.clone(),
        ));
        self.launch = Some(launch);
    }

    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        let (Some(root), Some(launch)) = (self.root.take(), self.launch.as_ref()) else {
            return Err(AdapterRuntimeError::LaunchUnavailable);
        };
        self.cwd = Some(root.as_path().to_owned());
        self.binding
            .launch_spec(self.epoch.get(), root, launch, &self.mcp)
    }

    fn capture_title_environment(&mut self, spec: &LaunchSpec) {
        self.titles.capture(spec);
    }
}

impl HarnessAdapter for ClaudeSdkRuntime {
    fn set_title_model_override(&mut self, model_id: Option<String>) {
        self.titles.set_model_override(model_id);
    }
    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        self.titles.start(&self.binding, input)
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        self.titles.poll();
        None
    }
    fn cancel_title(&mut self) {
        self.titles.cancel();
    }
    fn title_pending(&self) -> bool {
        self.titles.pending()
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.titles.take_result()
    }

    fn command_catalog_path(&self, frame: &Frame) -> crate::acp::transport::CommandWirePath {
        self.bridge
            .as_ref()
            .map_or(crate::acp::transport::CommandWirePath::Other, |bridge| {
                bridge.command_catalog_path(frame.as_bytes())
            })
    }

    fn available_commands(&self) -> Arc<CommandState> {
        self.project_terminal_handoff();
        self.active
            .as_ref()
            .map_or_else(Arc::default, |a| Arc::clone(&a.commands))
    }

    fn refresh_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.sent.len() >= MAX_OPEN_DELIVERIES || self.bridge()?.refreshing_commands() {
            return Ok(None);
        }
        let sdk = self
            .bridge()?
            .refresh_commands()
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let egress = self.control_egress(&sdk)?;
        Ok(Some(egress))
    }

    fn session_config(&self) -> Option<SessionConfig> {
        self.active.as_ref().map(|a| a.config.clone())
    }

    fn refusal_detail(&self) -> Option<RefusalDetail> {
        self.refusal_detail.clone()
    }

    fn config_pending(&self) -> bool {
        self.pending_config
    }

    fn configure(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.configure_inner(intent)
    }

    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        let goal = self
            .bridge
            .as_ref()
            .map(SdkBridge::goal_capabilities)
            .unwrap_or_default();
        self.capabilities
            .as_ref()
            .map(|capabilities| CapabilitySnapshotV1 {
                goal,
                ..capabilities.clone()
            })
    }

    /// Goal support follows the built-in `/goal` in the live catalog.
    fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.capabilities()
    }

    fn session_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.control_request(control)
    }

    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.fork_egress()
    }

    /// Claude Code holds nothing for a fork until its chat launches.
    fn release_fork(
        &mut self,
        _fork: &ExternalId,
        _committed: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.native = Some(crate::acp::goal::NativeRpcReply::Released);
        Ok(None)
    }

    fn defer_fork_release(&mut self, _fork: &ExternalId, _done: bool) -> bool {
        self.native = Some(crate::acp::goal::NativeRpcReply::Released);
        true
    }

    fn usage(&self) -> Option<Arc<sage_acp_protocol::usage::UsageCell>> {
        Some(Arc::clone(&self.usage))
    }

    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.usage_request()
    }

    fn abandon_passive_read(&mut self) {
        self.abandon_passive_requests();
    }

    fn goal_state(&self) -> Option<&crate::acp::goal::GoalState> {
        self.bridge.as_ref().map(SdkBridge::goal_state)
    }

    fn prepare_goal_command(
        &mut self,
        action: &crate::acp::goal::GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        self.prepare_goal(action)
    }

    fn native_rpc_pending(&self) -> bool {
        self.native.is_some() || self.bridge.as_ref().is_some_and(SdkBridge::controlling)
    }

    fn take_native_rpc_reply(&mut self) -> Option<crate::acp::goal::NativeRpcReply> {
        self.native.take()
    }

    fn skips_oversize_frames(&self) -> bool {
        true
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.command_inner(command)
    }

    fn cancel_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.cancel_permission_inner(request_id)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let sdk = decode_frame_with_catalog(frame.as_bytes(), || self.command_catalog_path(frame))
            .map_err(|_| AdapterRuntimeError::Frame)?;
        self.ingest_sdk(sdk, resources)
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        let Some(active) = self.active.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(turn) = active.turn.as_ref() else {
            return Ok(Vec::new());
        };
        let ids = TurnIds {
            binding_digest: self.binding.binding_digest(),
            runtime_epoch: self.epoch,
            session_id: &self.session_id,
            external_session_id: &active.external_id,
            turn: Some((&turn.external_turn_id, &turn.client_message_id)),
        };
        self.translator.unfinished_replies(&ids)
    }

    fn adopt_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adopt_turn_inner(client_message_id, resources)
    }

    fn harness_turn_mode(&self) -> Option<&'static str> {
        self.started.as_ref()?;
        self.selected_mode
    }

    fn answers_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.ingest_delivered(resources)
    }

    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        self.started.take().ok_or(AdapterRuntimeError::Operation)?;
        let declined = self
            .bridge()?
            .decline()
            .map_err(|_| AdapterRuntimeError::Operation)?;
        declined.replies.iter().map(settling).collect()
    }

    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest_oversize(frame)
    }
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: crate::acp::transport::StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest_oversize_with_resources(frame, error, resources)
    }

    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        self.commit_mandatory_egress_inner(token)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        self.resolve_egress_inner(token, resolution)
    }

    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
}

#[path = "runtime_commands.rs"]
mod commands;
#[path = "runtime_config.rs"]
mod config_mgmt;
#[path = "runtime_delivery.rs"]
mod delivery;
#[path = "runtime_factory.rs"]
mod factory;
#[path = "runtime_inbound.rs"]
mod inbound;
use inbound::settling;
#[path = "runtime_native.rs"]
pub(super) mod native;
pub(super) use native::sdk_capabilities;
#[path = "runtime_oversize.rs"]
mod oversize;
#[path = "runtime_steer.rs"]
mod steering;
use steering::Steering;

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
