use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterIdentity, AdapterRuntimeError,
    OrAdapterError, ResourceMapper as SharedResourceMapper, normalized_text,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{
        ExternalId, NormalizedPayload, SafeResourceRef, UnavailableResourceReason,
        session_event::SessionScopedEvent,
    },
    lifecycle::{TurnState, TurnTerminalReason},
};

use super::super::{
    StandardAcpHandshakeError,
    translator::{
        AdapterEvent as StandardEvent, PromptTerminal, ResourceMapper as StandardResourceMapper,
        usage::build_usage_limit_notice,
    },
};
use super::{
    DeferredPrompt, PendingRequest, StandardAcpRuntime, auth::parse_auth_methods,
    config::expect_config_result, map_translation, sending,
    session_ops::negotiate_initialize_capabilities, telling,
};

mod builtin_mcp;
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
            return self.finish_prompt_result(value);
        };
        let batch = match pending {
            PendingRequest::Initialize => self.initialize_response(value),
            PendingRequest::OpenSession {
                expected_id,
                loaded,
            } => self.finish_session_open(value, loaded, expected_id),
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
        self.sign_in.methods = parse_auth_methods(&value);
        let (capabilities, supports_additional_directories) =
            negotiate_initialize_capabilities(self.profile, &value)?;
        self.supports_additional_directories = supports_additional_directories;
        self.capabilities = Some(capabilities.clone());
        telling(SharedEvent::Initialized { capabilities })
    }

    fn set_mode_response(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        let Some(deferred) = self.pending_prompt.take() else {
            return telling(SharedEvent::IgnoredDuplicate);
        };
        if deferred.cancelled || self.close_pending {
            return telling(self.deferred_cancelled(deferred)?);
        }
        if let Some(options) = expect_config_result(&value)?.get("configOptions") {
            let _ = self.apply_config_options_value(options, false)?;
        } else {
            let _ = self.apply_current_mode_update(&deferred.mode_id);
        }
        sending(self.prompt(
            deferred.prompt,
            deferred.client_message_id,
            deferred.access_mode,
        )?)
    }

    fn deferred_cancelled(
        &self,
        deferred: DeferredPrompt,
    ) -> Result<SharedEvent, AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        let turn_id = self.turn_external_id("deferred", deferred.request_id)?;
        Ok(SharedEvent::Turn {
            id: AdapterIdentity {
                turn_id: Some(turn_id),
                turn_client_message_id: Some(deferred.client_message_id),
                ..self.session_identity(active.external_id.clone())
            },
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
        if self.turn().is_some() {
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
        if self.turn().map(|turn| turn.request_id) != Some(id) {
            return Err(AdapterRuntimeError::Frame);
        }
        if std::mem::take(&mut self.safety_alerted) {
            self.close_pending = false;
            self.finish_prompt_result(value)?;
            self.held = Default::default();
            return telling(SharedEvent::IgnoredLate);
        }
        self.finish_prompt_result(value)
    }

    fn finish_prompt_result(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        let active = self.active.as_mut().or_frame()?;
        let drained = active.coalescer.drain();
        let events = active
            .translator
            .translate_prompt_result_value(value)
            .map_err(map_translation)?;
        active.coalescer.clear();
        let mut closing = Vec::from_iter(self.finished_plan(&events));
        closing.extend(events);
        let mut all = std::mem::take(&mut self.deferred);
        all.extend(with_closing(drained, closing));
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
            let shared = match event {
                StandardEvent::Item {
                    external_key,
                    lifecycle,
                    tool_state,
                    payload,
                } => SharedEvent::Item {
                    id: self.item_identity(external_key)?,
                    lifecycle,
                    tool_state,
                    payload,
                },
                StandardEvent::FilePair {
                    external_key,
                    old_text,
                    new_text,
                } => SharedEvent::FilePair {
                    id: self.item_identity(external_key.clone())?,
                    external_item_id: external_key,
                    old_text,
                    new_text,
                },
                StandardEvent::TurnRunning => SharedEvent::Turn {
                    id: self.turn_identity()?,
                    state: TurnState::Running,
                },
                StandardEvent::TurnTerminal(state) => {
                    terminal = true;
                    SharedEvent::Turn {
                        id: self.turn_identity()?,
                        state: match state {
                            PromptTerminal::Completed => TurnState::Completed,
                            PromptTerminal::Cancelled => TurnState::Cancelled,
                            PromptTerminal::Failed => TurnState::Failed,
                        },
                    }
                }
                StandardEvent::Usage(payload) => SharedEvent::Usage {
                    turn_id: self.turn_identity()?,
                    payload,
                },
                StandardEvent::TurnSpend(report) => SharedEvent::TurnSpend {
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
                },
                StandardEvent::Session(event) => self.session_event(event)?,
                StandardEvent::ChildThreadItem {
                    external_key,
                    lifecycle,
                    payload,
                    child_thread_id,
                } => SharedEvent::ChildThreadItem {
                    id: self.item_identity(external_key)?,
                    lifecycle,
                    payload,
                    child_thread_id,
                },
                StandardEvent::ChildLiveItem {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                } => SharedEvent::ChildLiveItem {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                },
                StandardEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                } => SharedEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                },
                StandardEvent::UsageLimit(limit) => {
                    if let Some(notice) = build_usage_limit_notice(self.profile.agent_label, &limit)
                    {
                        out.push(self.session_event(SessionScopedEvent::Notice(notice))?);
                    }
                    SharedEvent::TerminalReason {
                        id: self.turn_identity()?,
                        reason: TurnTerminalReason::UsageLimit,
                        message: SafeText::new("turnTerminalReasonMessage", limit.message.as_str())
                            .ok(),
                        remediation: Some(
                            "Wait until your usage limit resets, or switch to another model or harness.",
                        ),
                        resets_at_ms: limit.resets_at_ms,
                    }
                }
                StandardEvent::Absorbed => SharedEvent::Absorbed,
                StandardEvent::IgnoredDuplicate => SharedEvent::IgnoredDuplicate,
                StandardEvent::IgnoredLate => SharedEvent::IgnoredLate,
            };
            out.push(shared);
        }
        if terminal {
            if let Some(turn_request_id) = self.turn().map(|turn| turn.request_id) {
                self.permissions.retain(|_, intent| {
                    intent.turn_request_id != turn_request_id
                        || intent.state != super::PermissionState::Pending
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

    pub(super) fn session_event(
        &self,
        event: SessionScopedEvent,
    ) -> Result<SharedEvent, AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        Ok(SharedEvent::Session {
            id: self.session_identity(active.external_id.clone()),
            event,
        })
    }

    pub(super) fn session_identity(&self, external_id: ExternalId) -> AdapterIdentity {
        AdapterIdentity {
            binding_digest: self.binding_digest,
            runtime_epoch: self.runtime_epoch,
            session_id: self.session_id.clone(),
            external_id,
            turn_id: None,
            turn_client_message_id: None,
        }
    }

    pub(super) fn turn_identity(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        self.item_identity(active.external_id.clone())
    }

    pub(super) fn item_identity(
        &self,
        external_id: ExternalId,
    ) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let turn = self.turn().or_frame()?;
        Ok(AdapterIdentity {
            turn_id: Some(turn.external_id.clone()),
            turn_client_message_id: Some(turn.client_message_id.clone()),
            ..self.session_identity(external_id)
        })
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

pub(super) fn with_closing(
    mut events: Vec<StandardEvent>,
    closing: Vec<StandardEvent>,
) -> Vec<StandardEvent> {
    fn key(event: &StandardEvent) -> Option<&ExternalId> {
        match event {
            StandardEvent::Item { external_key, .. } => Some(external_key),
            _ => None,
        }
    }
    events.retain(|event| {
        key(event).is_none_or(|open| !closing.iter().any(|closed| key(closed) == Some(open)))
    });
    events.extend(closing);
    events
}

fn unsupported(label: &str, method: &str) -> Result<NormalizedPayload, AdapterRuntimeError> {
    Ok(NormalizedPayload::Unsupported {
        external_kind: normalized_text("externalKind", method).or_frame()?,
        summary: normalized_text(
            "unsupportedSummary",
            &format!("{label} ACP message is outside the mapped standard ACP surface"),
        )
        .or_frame()?,
    })
}
