use std::collections::{BTreeMap, VecDeque};

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, EgressToken, Frame, HarnessAdapter, ResourceMapper, request_payload_digest,
};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::{CapabilitySnapshotV1, ExternalId},
};

use super::{AdapterError, ModelSummary, Operation, Outbound, PiTranslator};

mod construct;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixtures;
mod ingress;
mod launch;
mod request_types;
mod support;

pub(crate) use launch::PiLaunch;
use request_types::{DeliveryPhase, RequestKind, RequestReservation};

pub(super) struct TurnIntent {
    external_id: ExternalId,
    client_message_id: RequiredText<512>,
    text_id: Option<ExternalId>,
    text_snapshot: Option<sage_acp_core::ReplyStream>,
    compaction_id: Option<ExternalId>,
    dialog_notices: u8,
    thought_id: Option<ExternalId>,
    thought_snapshot: Option<sage_acp_core::ReplyStream>,
    tools: BTreeMap<String, sage_acp_protocol::intent::NormalizedPayload>,
    tool_snapshot_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DenyStage {
    Prepared,
    Committed,
    Queued,
    Written,
}

pub(super) struct DenyIntent {
    pub(super) request_id: ExternalId,
    pub(super) command_id: String,
    pub(super) stage: DenyStage,
    pub(super) releases: bool,
}

pub struct PiRuntime {
    pub(super) bridge: Option<super::bridge::Bridge>,
    pub(super) translator: PiTranslator,
    pub(super) binding_digest: [u8; 32],
    pub(super) runtime_epoch: RuntimeEpoch,
    pub(super) session_id: SageAgentSessionId,
    pub(super) external_session: Option<ExternalId>,
    session_dir: Option<std::path::PathBuf>,
    session_file: Option<RequiredText<3072>>,
    pub(super) active_turn: Option<TurnIntent>,
    steering: support::Steering,
    pub(super) deny: Option<DenyIntent>,
    cancelled_dialogs: BTreeMap<String, DenyStage>,
    recent_cancelled_dialogs: VecDeque<String>,
    questions: support::Questions,
    staged_initialize: Option<Outbound>,
    reservations: BTreeMap<u64, RequestReservation>,
    next_egress: u64,
    next_item: u64,
    pub(super) model_count: u16,
    pub(super) current_model: Option<String>,
    pub(super) available_models: Vec<ModelSummary>,
    pub(super) current_thinking: Option<String>,
    pub(super) available_thinking: Vec<String>,
    pub(super) auto_compaction: Option<bool>,
    commands: std::sync::Arc<sage_acp_core::CommandState>,
    commands_pending: bool,
    commands_discovered: bool,
    configuration_dirty: bool,
    model_request: Option<(String, String)>,
    model_disagreed: bool,
    configuration_models_pending: bool,
    pub(super) thinking_request_session: Option<ExternalId>,
    pub(super) thinking_request_owner: Option<(SageAgentSessionId, RuntimeEpoch)>,
    pub(super) thinking_request_command: Option<String>,
    pub(super) refresh_thinking_after_model: bool,
    pub(super) thinking_hydration_failed: bool,
    pub(super) initialized: bool,
    poisoned: bool,
    pub(super) native_pending: Option<String>,
    pub(super) native_rpc_reply: Option<sage_acp_core::NativeRpcReply>,
    pub(super) usage: std::sync::Arc<sage_acp_protocol::usage::UsageCell>,
    pub(super) chrome: super::chrome::PiChrome,
    fork: Option<support::Fork>,
    forks: Vec<support::ForkCopy>,
    launch: Option<Box<dyn PiLaunch>>,
    pub(super) title_launch: Option<super::title_launch::TitleLaunch>,
    pub(super) title_request: Option<super::title_request::TitleRequest>,
    pub(super) title_result: Option<Option<String>>,
    pub(super) title_model_override: Option<String>,
    pub(super) artifact_capability: Option<std::sync::Arc<dyn sage_acp_core::ArtifactCapability>>,
    artifact_stream: support::PiArtifactStream,
    pub(super) agents_capability: Option<std::sync::Arc<dyn sage_acp_core::AgentsCapability>>,
    pending_agents: support::PendingAgentCalls,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) remove_file_for_test: fn(&std::path::Path) -> std::io::Result<()>,
}

impl HarnessAdapter for PiRuntime {
    fn next_request_deadline(&self) -> Option<std::time::Instant> {
        self.next_deadline()
    }
    fn poll_request_deadlines(
        &mut self,
        _resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.poll_deadlines()
    }
    fn cancel_permission(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.cancel_pending_question(request_id.as_str()).map(Some)
    }
    fn defer_cancel(&mut self) -> bool {
        if !self.questions.idle_turn() {
            return false;
        }
        self.questions.cancel();
        self.questions.reply_pending = true;
        true
    }
    fn set_title_model_override(&mut self, model_id: Option<String>) {
        self.title_model_override = model_id;
    }
    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        self.begin_title_request(input)
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        self.poll_title_request()
    }
    fn cancel_title(&mut self) {
        if let Some(request) = &mut self.title_request {
            request.cancel();
        }
    }
    fn title_pending(&self) -> bool {
        self.title_request.is_some()
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.poll_title();
        self.title_result.take()
    }
    fn envelope_spec(&self) -> sage_acp_core::EnvelopeSpec {
        sage_acp_core::EnvelopeSpec::PI_RPC
    }
    fn accept_oversized_response(
        &mut self,
        id: &sage_acp_core::EnvelopeId,
    ) -> sage_acp_core::OversizedResponseOutcome {
        self.translator.accept_oversized_response(id)
    }
    fn oversize_notification(
        &mut self,
        method: Option<sage_acp_core::BoundedMethodTag>,
        bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.translator.note_oversize_notification(method, bytes);
        Ok(None)
    }
    fn available_commands(&self) -> std::sync::Arc<sage_acp_core::CommandState> {
        self.project_terminal_handoff();
        std::sync::Arc::clone(&self.commands)
    }
    fn discover_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.discover_commands_inner()
    }
    fn refresh_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.refresh_commands_inner()
    }
    fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        self.model_session_config()
    }

    fn model_config_hydration(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Ok(self.hydrate_thinking_config())
    }

    fn config_hydrating(&self) -> bool {
        self.thinking_config_hydrating()
    }

    fn config_pending(&self) -> bool {
        self.translator.model_config_pending()
    }

    fn configure(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.configure_session(intent).map(Some)
    }

    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.initialized.then(|| self.snapshot())
    }

    fn native_rpc_pending(&self) -> bool {
        self.native_pending.is_some()
    }

    fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::NativeRpcReply> {
        self.native_rpc_reply.take()
    }

    fn usage(&self) -> Option<std::sync::Arc<sage_acp_protocol::usage::UsageCell>> {
        Some(std::sync::Arc::clone(&self.usage))
    }

    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.begin_native(super::NativeRequest::SessionStats)
    }

    fn abandon_passive_read(&mut self) {
        self.abandon_native();
    }

    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.begin_fork()
    }

    fn release_fork(
        &mut self,
        fork: &ExternalId,
        committed: bool,
    ) -> sage_acp_core::AdapterOptionalEgress {
        self.release_fork_copy(fork, committed)
    }

    fn defer_fork_release(&mut self, fork: &ExternalId, committed: bool) -> bool {
        self.release_fork_copy(fork, committed).is_ok()
    }

    fn session_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.begin_control(control)
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.poisoned {
            return Err(AdapterRuntimeError::Operation);
        }
        match command {
            AdapterCommand::Steer { prompt, .. } => self.begin_steer(&prompt),
            AdapterCommand::Initialize => self.begin_initialize(),
            AdapterCommand::ModelPage { cursor: None } if self.initialized => {
                self.begin_one(Operation::GetModels, RequestKind::Models)
            }
            AdapterCommand::ModelPage { .. } => Err(AdapterRuntimeError::UnsupportedCommand),
            AdapterCommand::NewSession {
                model: Some(model), ..
            } if self.initialized && self.current_model.as_deref() == Some(model.as_str()) => {
                self.begin_one(Operation::NewSession, RequestKind::NewSession)
            }
            AdapterCommand::NewSession { model: Some(_), .. } => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
            AdapterCommand::NewSession { .. } if self.initialized => {
                self.begin_one(Operation::NewSession, RequestKind::NewSession)
            }
            AdapterCommand::NewSession { .. } => Err(AdapterRuntimeError::Operation),
            AdapterCommand::ResumeSession {
                external_session_id,
                ..
            } => self.begin_resume(&external_session_id),
            AdapterCommand::LoadSession { .. } | AdapterCommand::CloseSession => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
            AdapterCommand::Prompt {
                prompt,
                client_message_id,
                access_mode,
            } => {
                self.require_bridge_ready()?;
                if self.external_session.is_none() || self.active_turn.is_some() {
                    return Err(AdapterRuntimeError::Operation);
                }
                let external_id =
                    ExternalId::new("piTurnId", client_message_id.as_str().to_owned())
                        .map_err(|_| AdapterRuntimeError::Operation)?;
                let egress = self.begin_prompt(&prompt, external_id.as_str())?;
                self.commands_discovered = false;
                self.chrome.clear_offer();
                self.active_turn = Some(TurnIntent::new(external_id, client_message_id));
                self.begin_bridge_turn(access_mode);
                Ok(egress)
            }
            AdapterCommand::Cancel if self.active_turn.is_some() => {
                if let Some(reply) = self.cancel_question_turn()? {
                    return Ok(reply);
                }
                self.discard_bridge_edit();
                self.begin_one(Operation::Abort, RequestKind::Cancel)
            }
            AdapterCommand::Cancel => Err(AdapterRuntimeError::Operation),
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } => self.resolve_later_permission(&request_id, decision),
        }
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest_frame(frame, resources)
    }

    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Ok(batch) = self.discard_invalid_response(frame) {
            return Ok(batch);
        }
        match super::dense::try_compact_dense_event(frame, error) {
            Some(super::dense::DensePiFrame::Compacted(value)) => {
                self.ingest_dense_value(value, resources)
            }
            Some(super::dense::DensePiFrame::CancelUiRequest(id)) => {
                super::dense::cancel_ui_batch(&id)
            }
            Some(super::dense::DensePiFrame::IgnoreNonCritical) => {
                AdapterBatch::new(vec![AdapterEvent::IgnoredLate], Vec::new())
            }
            None => Err(AdapterRuntimeError::Frame),
        }
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        self.whole_unfinished_replies()
    }

    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        if token.cancelled_permission_request().is_some() {
            return self.commit_dialog_cancel(token);
        }
        self.commit_deny(token)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        self.resolve_bridge_egress(&token, resolution)?;
        if token.is_notification() {
            return if matches!(
                resolution,
                EgressResolution::Queued | EgressResolution::Written
            ) {
                Ok(())
            } else {
                self.discard_bridge_edit();
                self.poisoned = true;
                Err(AdapterRuntimeError::MandatoryDenyTeardown)
            };
        }
        if token.cancelled_permission_request().is_some() {
            return self.resolve_dialog_cancel(token, resolution);
        }
        if token.deny_request().is_some() {
            if resolution == EgressResolution::Written {
                self.question_reply_written(token.deny_request().expect("deny token").0);
            }
            return self.resolve_deny(token, resolution);
        }
        if token.allow_request().is_some() {
            return match resolution {
                EgressResolution::Queued => Ok(()),
                EgressResolution::Written => {
                    self.question_reply_written(token.allow_request().expect("allow token"));
                    self.deny = None;
                    Ok(())
                }
                EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown => Err(AdapterRuntimeError::EgressIntent),
            };
        }
        self.resolve_request(&token, resolution)
    }
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.cancelled_questions()
    }
    fn harness_turn_authority(&self) -> Option<sage_acp_core::HarnessTurnAuthority> {
        self.questions
            .starting()
            .then_some(sage_acp_core::HarnessTurnAuthority::Questions)
    }
    fn adopt_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        _resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adopt_questions(client_message_id)
    }
    fn answers_delivered(
        &mut self,
        _resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.follow_delivered_answers()
    }
    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        self.decline_questions()
    }
}

#[cfg(test)]
mod tests;
