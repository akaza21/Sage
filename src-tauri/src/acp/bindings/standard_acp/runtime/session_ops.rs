//! Standard ACP session lifecycle operations: `initialize` capability
//! negotiation, `session/new`, `session/resume`, and `session/load`.

use serde_json::{Value, json};

use crate::acp::bindings::adapter::{
    AdapterBatch, AdapterEgress, AdapterEvent as SharedEvent, AdapterRuntimeError,
};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{CapabilitySnapshotV1, ExternalId, ModelId, session_event::SessionScopedEvent},
    session_config::{ConfigKind, SessionConfig},
};

use super::super::{
    StandardAcpHandshakeError, StandardAcpProfile, translator::StandardAcpTranslator,
};
use super::{
    ActiveSession, PendingRequest, StandardAcpRuntime,
    auth::PendingSessionOpen,
    config::{DEFAULT_SENTINEL, parse_session_config},
    config_parse::{all_choices, is_model_option},
    ingress::handshake_error,
    map_translation,
};

pub(super) fn model_option_choice(
    config: &SessionConfig,
    requested: &str,
) -> Option<(String, bool)> {
    if requested == DEFAULT_SENTINEL {
        return None;
    }
    let option = config
        .config_options
        .as_slice()
        .iter()
        .find(|o| is_model_option(o))?;
    let ConfigKind::Select {
        current_value,
        options,
    } = &option.kind
    else {
        return None;
    };
    all_choices(options)
        .any(|c| c.value.as_str() == requested)
        .then(|| {
            (
                option.id.as_str().to_owned(),
                current_value.as_str() == requested,
            )
        })
}

pub(super) fn negotiate_initialize_capabilities(
    profile: &StandardAcpProfile,
    value: &Value,
) -> Result<(CapabilitySnapshotV1, bool), AdapterRuntimeError> {
    let ceiling = profile.capability_ceiling;
    let agent_caps = value.pointer("/result/agentCapabilities");
    let session_caps = agent_caps.and_then(|caps| caps.get("sessionCapabilities"));
    let load_session = ceiling.load_session
        && (agent_caps
            .and_then(|caps| caps.get("loadSession"))
            .and_then(Value::as_bool)
            == Some(true)
            || session_caps
                .and_then(|caps| caps.get("load"))
                .is_some_and(Value::is_object));
    let resume_session = ceiling.resume_session
        && session_caps
            .and_then(|caps| caps.get("resume"))
            .is_some_and(Value::is_object);
    let close_session = profile.close_characterised
        || session_caps
            .and_then(|caps| caps.get("close"))
            .is_some_and(Value::is_object);
    let list_sessions = session_caps
        .and_then(|caps| caps.get("list"))
        .is_some_and(Value::is_object);
    let native_session_import =
        ceiling.native_session_import && list_sessions && (load_session || resume_session);
    let supports_additional_directories = session_caps
        .and_then(|caps| caps.get("additionalDirectories"))
        .is_some_and(Value::is_object);

    let capabilities = CapabilitySnapshotV1 {
        schema_version: sage_acp_protocol::contract::SchemaVersionV1,
        protocol_version: RequiredText::new("protocolVersion", "1")
            .map_err(|_| AdapterRuntimeError::Frame)?,
        new_session: true,
        resume_session,
        load_session,
        close_session,
        prompt: true,
        cancel: true,
        rewind: sage_acp_protocol::intent::RewindCapability::latest_fork(false),
        native_session_compact: false,
        native_session_import,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: ceiling.active_turn_steer,
        child_conversation_projection: false,
        child_transcript_read: ceiling.collaboration_event_projection,
        permission_reject_reason: false,
        model_change_during_turn: false,
        collaboration_event_projection: ceiling.collaboration_event_projection,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: sage_acp_protocol::intent::offers_prompt_capability(
            value,
            "embeddedContext",
        ),
        prompt_images: ceiling.prompt_images
            && sage_acp_protocol::intent::offers_prompt_capability(value, "image"),
        config_count: 0,
    };
    Ok((capabilities, supports_additional_directories))
}

impl StandardAcpRuntime {
    pub(super) fn new_session_cmd(
        &mut self,
        native_root: String,
        model: Option<ModelId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.new_session)
            || self.active.is_some()
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let root = RequiredText::<16_384>::new("nativeRoot", native_root)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let additional = self.wire_additional_directories();
        let value = self
            .handshake
            .new_session_with_dirs(root.as_str(), &additional)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let egress = self.reserve(PendingRequest::NewSession, value)?;
        self.pending_initial_model = model.clone();
        self.sign_in.remember_open(PendingSessionOpen::New {
            root: root.as_str().to_owned(),
            model,
        });
        Ok(egress)
    }

    pub(super) fn resume_session_cmd(
        &mut self,
        external_session_id: ExternalId,
        native_root: String,
        model: Option<ModelId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.resume_session)
            || self.active.is_some()
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let root = RequiredText::<16_384>::new("nativeRoot", native_root)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let additional = self.wire_additional_directories();
        let value = self
            .handshake
            .resume_session(external_session_id.as_str(), root.as_str(), &additional)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let egress = self.reserve(
            PendingRequest::ResumeSession {
                expected_id: external_session_id.clone(),
            },
            value,
        )?;
        self.pending_initial_model = model.clone();
        self.sign_in.remember_open(PendingSessionOpen::Resume {
            external_session_id,
            root: root.as_str().to_owned(),
            model,
        });
        Ok(egress)
    }

    pub(super) fn load_session_cmd(
        &mut self,
        external_session_id: ExternalId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.load_session)
            || self.active.is_some()
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let cwd_path = sage_core::win32_path::simplified(&self.workspace_root);
        let cwd = cwd_path.to_str().ok_or(AdapterRuntimeError::Operation)?;
        let additional = self.wire_additional_directories();
        let value = self
            .handshake
            .load_session(external_session_id.as_str(), cwd, &additional)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let egress = self.reserve(
            PendingRequest::LoadSession {
                expected_id: external_session_id.clone(),
            },
            value,
        )?;
        self.sign_in.remember_open(PendingSessionOpen::Load {
            external_session_id,
        });
        Ok(egress)
    }

    fn wire_additional_directories(&self) -> Vec<String> {
        if !self.supports_additional_directories {
            return Vec::new();
        }
        self.additional_roots
            .iter()
            .filter_map(|root| {
                sage_core::win32_path::simplified(root)
                    .to_str()
                    .map(str::to_owned)
            })
            .collect()
    }

    pub(super) fn finish_session_open(
        &mut self,
        value: Value,
        loaded: bool,
        expected_id: Option<ExternalId>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let accepted = match expected_id.as_ref() {
            Some(expected) => self
                .handshake
                .accept_existing_session(&value, expected.as_str()),
            None => self.handshake.accept_new_session(&value),
        };
        let external_id = match accepted {
            Err(StandardAcpHandshakeError::SignInRequired)
                if self.profile.authenticate_on_auth_required =>
            {
                self.pending_initial_model = None;
                return self.sign_in_required();
            }
            accepted => accepted.map_err(handshake_error).and_then(|id| {
                ExternalId::new("externalSessionId", id).map_err(|_| AdapterRuntimeError::Frame)
            })?,
        };
        let result = value.get("result").unwrap_or(&Value::Null);
        let config = parse_session_config(result, None);
        self.config_hydrating =
            config.config_options.as_slice().is_empty() && config.modes.is_none();
        self.install_session_config(config);

        let translator = StandardAcpTranslator::new(self.profile, external_id.as_str())
            .map_err(map_translation)?;
        self.active = Some(ActiveSession {
            commands: std::mem::take(&mut self.loading_commands),
            external_id: external_id.clone(),
            translator,
            coalescer: super::super::translator::StreamCoalescer::new(),
            turn: None,
        });
        self.source.session_ready();

        if let Some(requested_model) = self.pending_initial_model.take()
            && let Some((config_id, already_selected)) = self
                .session_config
                .as_ref()
                .and_then(|config| model_option_choice(config, requested_model.as_str()))
            && !already_selected
        {
            let id = self.next_request_id.saturating_add(1);
            let egress = self.reserve(
                PendingRequest::InitialModel {
                    external_id,
                    loaded,
                    model_id: requested_model.clone(),
                },
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "session/set_config_option",
                    "params": {
                        "sessionId": self.active.as_ref().expect("active").external_id.as_str(),
                        "configId": config_id,
                        "value": requested_model.as_str(),
                    }
                }),
            )?;
            return AdapterBatch::new(Vec::new(), vec![egress]);
        }

        let mut events = vec![SharedEvent::SessionReady {
            id: self.session_identity(external_id.clone()),
            loaded,
        }];
        if let Some(model_id) = self.effective_model_id() {
            events.push(SharedEvent::Session {
                id: self.session_identity(external_id),
                event: SessionScopedEvent::TurnModel { model_id },
            });
        }
        AdapterBatch::new(events, Vec::new())
    }

    pub(super) fn loading_session_id(&self) -> Option<&str> {
        self.pending.values().find_map(|pending| match pending {
            PendingRequest::LoadSession { expected_id } => Some(expected_id.as_str()),
            _ => None,
        })
    }
}
