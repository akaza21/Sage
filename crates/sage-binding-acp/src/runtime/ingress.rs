use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterIdentity, AdapterRuntimeError,
    ResourceMapper as SharedResourceMapper, normalized_text,
};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{ExternalId, NormalizedPayload, SafeResourceRef, UnavailableResourceReason},
    lifecycle::TurnState,
};

use super::super::{
    StandardAcpHandshakeError,
    translator::{
        AdapterEvent as StandardEvent, PromptTerminal, ResourceMapper as StandardResourceMapper,
    },
};
use super::{
    DeferredPrompt, PendingRequest, StandardAcpRuntime, map_translation,
    session_ops::negotiate_initialize_capabilities,
};

mod builtin_mcp;
mod child;
mod client_fs;
mod client_fs_read;
mod created_file;
mod own_files;
mod path;
pub(super) mod path_norm;
pub(super) mod permission;
mod permission_egress;
mod safety;
pub(super) use permission_egress::permission_egress;

impl StandardAcpRuntime {
    pub(super) fn ingest_response(
        &mut self,
        value: Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = super::response_id(&value)?;
        let Some(pending) = self.pending.remove(&id) else {
            return self.ingest_late_prompt_response(value);
        };
        let batch = match pending {
            PendingRequest::Initialize => self.initialize_response(value),
            PendingRequest::NewSession => self.finish_session_open(value, false, None),
            PendingRequest::ResumeSession { expected_id } => {
                self.finish_session_open(value, false, Some(expected_id))
            }
            PendingRequest::LoadSession { expected_id } => {
                self.finish_session_open(value, true, Some(expected_id))
            }
            PendingRequest::InitialModel {
                external_id,
                loaded,
                model_id,
            } => self.initial_model_response(value, external_id, loaded, model_id),
            PendingRequest::Authenticate => self.authenticate_response(value),
            PendingRequest::Prompt => self.prompt_response(value, id),
            PendingRequest::Steer => self.steer_response(value, id),
            PendingRequest::SetMode => self.set_mode_response(value),
            PendingRequest::SetConfigOption {
                config_id,
                value: applied,
            } => self.set_config_option_response(value, config_id, applied),
            PendingRequest::SetConfigMode { mode_id } => {
                self.set_config_mode_response(value, mode_id)
            }
            PendingRequest::CloseSession => self.close_session_response(value),
        };
        if batch.is_ok() && self.delivery_unknown == Some(id) {
            self.delivery_unknown = None;
        }
        batch
    }

    fn initialize_response(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.handshake
            .accept_initialize(&value)
            .map_err(handshake_error)?;
        self.sign_in.accept_initialize(&value);
        let (capabilities, supports_additional_directories) =
            negotiate_initialize_capabilities(self.profile, &value)?;
        self.supports_additional_directories = supports_additional_directories;
        self.capabilities = Some(capabilities.clone());
        AdapterBatch::new(vec![SharedEvent::Initialized { capabilities }], Vec::new())
    }

    fn set_mode_response(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        let Some(deferred) = self.pending_prompt.take() else {
            return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], Vec::new());
        };
        if deferred.cancelled || self.close_pending {
            return AdapterBatch::new(vec![self.deferred_cancelled(deferred)?], Vec::new());
        }
        if value.get("error").is_some() {
            return Err(AdapterRuntimeError::ConfigMutationRejected);
        }
        if !value.get("result").is_some_and(Value::is_object) {
            return Err(AdapterRuntimeError::Frame);
        }
        if let Some(options) = value.pointer("/result/configOptions") {
            let _ = self.apply_config_options_value(options, false)?;
        } else {
            let _ = self.apply_current_mode_update(&deferred.mode_id);
        }
        let egress = self.prompt(
            deferred.prompt,
            deferred.client_message_id,
            deferred.access_mode,
        )?;
        AdapterBatch::new(Vec::new(), vec![egress])
    }

    fn deferred_cancelled(
        &self,
        deferred: DeferredPrompt,
    ) -> Result<SharedEvent, AdapterRuntimeError> {
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        let turn_id = self.turn_external_id("deferred", deferred.request_id)?;
        Ok(SharedEvent::Turn {
            id: identity(
                self.binding_digest,
                self.runtime_epoch,
                &self.session_id,
                active.external_id.clone(),
                Some(turn_id),
                Some(deferred.client_message_id),
            ),
            state: TurnState::Cancelled,
        })
    }

    fn close_session_response(
        &mut self,
        value: Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if value.get("error").is_some() || !value.get("result").is_some_and(Value::is_object) {
            return Err(AdapterRuntimeError::Frame);
        }
        let mut events = Vec::new();
        if let Some(deferred) = self.pending_prompt.take() {
            events.push(self.deferred_cancelled(deferred)?);
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.turn.is_some())
        {
            self.close_pending = true;
        } else {
            self.active = None;
        }
        events.push(SharedEvent::Acknowledged);
        AdapterBatch::new(events, Vec::new())
    }

    fn prompt_response(
        &mut self,
        value: Value,
        id: u64,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        if active.turn.as_ref().map(|turn| turn.request_id) != Some(id) {
            return Err(AdapterRuntimeError::Frame);
        }
        if std::mem::take(&mut self.safety_alerted) {
            self.close_pending = false;
            self.finish_prompt_result(value)?;
            self.held = Default::default();
            return AdapterBatch::new(vec![SharedEvent::IgnoredLate], Vec::new());
        }
        self.finish_prompt_result(value)
    }

    fn ingest_late_prompt_response(
        &mut self,
        value: Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.finish_prompt_result(value)
    }

    fn finish_prompt_result(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Frame)?;
        let mut drained = active.coalescer.drain();
        let events = active
            .translator
            .translate_prompt_result_value(value)
            .map_err(map_translation)?;
        active.coalescer.clear();
        drained.retain(|event| {
            let StandardEvent::Item { external_key, .. } = event else {
                return true;
            };
            !events.iter().any(|item| {
                matches!(
                    item,
                    StandardEvent::Item {
                        external_key: terminal_key,
                        ..
                    } if terminal_key == external_key
                )
            })
        });
        let mut all = std::mem::take(&mut self.deferred);
        all.extend(drained);
        all.extend(self.finished_plan(&events));
        all.extend(events);
        self.translate(all)
    }

    pub(super) fn translate(
        &mut self,
        events: Vec<StandardEvent>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let shared = self.translate_events(events)?;
        self.held.split_batch(shared, Vec::new())
    }

    pub(super) fn translate_events(
        &mut self,
        events: Vec<StandardEvent>,
    ) -> Result<Vec<SharedEvent>, AdapterRuntimeError> {
        let events = self.without_own_file_changes(events);
        let mut out = Vec::with_capacity(events.len());
        let mut terminal = false;
        for event in events {
            let Some(event) = self.push_child_event(&mut out, event)? else {
                continue;
            };
            match event {
                StandardEvent::Item {
                    external_key,
                    lifecycle,
                    tool_state,
                    payload,
                } => out.push(SharedEvent::Item {
                    id: self.item_identity(external_key)?,
                    lifecycle,
                    tool_state,
                    payload,
                }),
                StandardEvent::FilePair {
                    external_key,
                    old_text,
                    new_text,
                } => out.push(SharedEvent::FilePair {
                    id: self.item_identity(external_key.clone())?,
                    external_item_id: external_key,
                    old_text,
                    new_text,
                }),
                StandardEvent::TurnRunning => out.push(SharedEvent::Turn {
                    id: self.turn_identity()?,
                    state: TurnState::Running,
                }),
                StandardEvent::TurnTerminal(terminal_state) => {
                    out.push(SharedEvent::Turn {
                        id: self.turn_identity()?,
                        state: turn_state(terminal_state),
                    });
                    terminal = true;
                }
                StandardEvent::Usage(payload) => out.push(SharedEvent::Usage {
                    turn_id: self.turn_identity()?,
                    payload,
                }),
                StandardEvent::TurnSpend(report) => out.push(SharedEvent::TurnSpend {
                    turn_id: self.turn_identity()?,
                    input_tokens: report.input_tokens,
                    output_tokens: report.output_tokens,
                    cache_read_tokens: report.cache_read_tokens,
                    cache_write_tokens: report.cache_write_tokens,
                    cost_micros: report.cost_micros,
                    model_id: report
                        .model_id
                        .or_else(|| self.effective_model_id().map(|m| m.as_str().to_owned())),
                    provider_id: report.provider_id,
                }),
                StandardEvent::Session(session_event) => {
                    let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
                    out.push(SharedEvent::Session {
                        id: self.session_identity(active.external_id.clone()),
                        event: session_event,
                    });
                }
                StandardEvent::UsageLimit(_)
                | StandardEvent::ChildThreadItem { .. }
                | StandardEvent::ChildLiveItem { .. }
                | StandardEvent::ChildTurnStatus { .. } => unreachable!(),
                StandardEvent::Absorbed => out.push(SharedEvent::Absorbed),
                StandardEvent::IgnoredDuplicate => out.push(SharedEvent::IgnoredDuplicate),
                StandardEvent::IgnoredLate => out.push(SharedEvent::IgnoredLate),
            }
        }
        if terminal {
            let ending_turn = self
                .active
                .as_ref()
                .and_then(|active| active.turn.as_ref())
                .map(|turn| turn.request_id);
            if let Some(turn_request_id) = ending_turn {
                self.permissions.retain(|_, intent| {
                    !(intent.turn_request_id == turn_request_id
                        && intent.state == super::PermissionState::Pending)
                });
                self.retire_turn_elicitations(turn_request_id);
            }
            self.artifact_stream.clear();
            if self.close_pending {
                self.active = None;
                self.close_pending = false;
            } else if let Some(active) = self.active.as_mut() {
                active.turn = None;
            }
        }
        Ok(out)
    }

    pub(super) fn session_identity(&self, external_id: ExternalId) -> AdapterIdentity {
        identity(
            self.binding_digest,
            self.runtime_epoch,
            &self.session_id,
            external_id,
            None,
            None,
        )
    }

    pub(super) fn turn_identity(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        let turn = active.turn.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        Ok(identity(
            self.binding_digest,
            self.runtime_epoch,
            &self.session_id,
            active.external_id.clone(),
            Some(turn.external_id.clone()),
            Some(turn.client_message_id.clone()),
        ))
    }

    pub(super) fn item_identity(
        &self,
        external_id: ExternalId,
    ) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let mut identity = self.turn_identity()?;
        identity.external_id = external_id;
        Ok(identity)
    }
}

struct MapperBridge<'a>(&'a dyn SharedResourceMapper);

impl StandardResourceMapper for MapperBridge<'_> {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        self.0
            .map_existing(&path_norm::normalized_wire_path(absolute_path))
    }

    fn map_missing_display(&self, absolute_path: &str) -> Option<SafeResourceRef> {
        self.0
            .map_missing_display(&path_norm::normalized_wire_path(absolute_path))
    }

    fn lexical_roots(&self) -> Vec<&std::path::Path> {
        self.0.lexical_roots()
    }
}

pub(super) fn handshake_error(error: StandardAcpHandshakeError) -> AdapterRuntimeError {
    match error {
        StandardAcpHandshakeError::SignInRequired => AdapterRuntimeError::SignInRequired,
        StandardAcpHandshakeError::SessionNotFound => AdapterRuntimeError::SessionNotFound,
        StandardAcpHandshakeError::Frame | StandardAcpHandshakeError::Operation => {
            AdapterRuntimeError::Frame
        }
    }
}

fn identity(
    binding_digest: [u8; 32],
    runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
    external_id: ExternalId,
    turn_id: Option<ExternalId>,
    turn_client_message_id: Option<RequiredText<512>>,
) -> AdapterIdentity {
    AdapterIdentity {
        binding_digest,
        runtime_epoch,
        session_id: session_id.clone(),
        external_id,
        turn_id,
        turn_client_message_id,
    }
}

fn turn_state(terminal: PromptTerminal) -> TurnState {
    match terminal {
        PromptTerminal::Completed => TurnState::Completed,
        PromptTerminal::Cancelled => TurnState::Cancelled,
        PromptTerminal::Failed => TurnState::Failed,
    }
}

fn unsupported(label: &str, method: &str) -> Result<NormalizedPayload, AdapterRuntimeError> {
    Ok(NormalizedPayload::Unsupported {
        external_kind: normalized_text("externalKind", method)
            .map_err(|_| AdapterRuntimeError::Frame)?,
        summary: normalized_text(
            "unsupportedSummary",
            &format!("{label} ACP message is outside the mapped standard ACP surface"),
        )
        .map_err(|_| AdapterRuntimeError::Frame)?,
    })
}
