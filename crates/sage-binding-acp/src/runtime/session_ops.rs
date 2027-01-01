use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent as SharedEvent, AdapterRuntimeError, OrAdapterError,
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

    let supports_fork = ceiling.fork_session
        && session_caps
            .and_then(|caps| caps.get("fork"))
            .is_some_and(Value::is_object);
    let rewind = if supports_fork {
        sage_acp_protocol::intent::RewindCapability {
            effects: sage_acp_protocol::intent::RewindEffects {
                conversation: true,
                files: false,
                file_preview: false,
            },
            targets: sage_acp_protocol::intent::RewindTargets::AnyTurn,
            fork_at: true,
            on_resume: false,
            runtime_checkpoint: false,
            fork_latest: false,
            fork_rebind: true,
        }
    } else {
        sage_acp_protocol::intent::RewindCapability::default()
    };

    let capabilities = CapabilitySnapshotV1 {
        resume_session,
        load_session,
        close_session,
        rewind,
        native_session_import,
        active_turn_steer: ceiling.active_turn_steer,
        child_transcript_read: ceiling.collaboration_event_projection,
        collaboration_event_projection: ceiling.collaboration_event_projection,
        prompt_resources: sage_acp_protocol::intent::offers_prompt_capability(
            value,
            "embeddedContext",
        ),
        prompt_images: ceiling.prompt_images
            && sage_acp_protocol::intent::offers_prompt_capability(value, "image"),
        ..CapabilitySnapshotV1::new(RequiredText::new("protocolVersion", "1").or_frame()?)
    };
    Ok((capabilities, supports_additional_directories))
}

impl StandardAcpRuntime {
    pub(super) fn new_session_cmd(
        &mut self,
        native_root: String,
        model: Option<ModelId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let additional = self.begin_session_open(|offers| offers.new_session)?;
        let root = RequiredText::<16_384>::new("nativeRoot", native_root).or_operation()?;
        let value = self
            .handshake
            .new_session_with_dirs(root.as_str(), &additional)
            .or_operation()?;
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
        let offers = self.capabilities.as_ref();
        if offers.is_some_and(|offers| !offers.resume_session) {
            return Err(AdapterRuntimeError::SessionNotFound);
        }
        let additional = self.begin_session_open(|offers| offers.resume_session)?;
        let root = RequiredText::<16_384>::new("nativeRoot", native_root).or_operation()?;
        let value = self
            .handshake
            .resume_session(external_session_id.as_str(), root.as_str(), &additional)
            .or_operation()?;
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
        let additional = self.begin_session_open(|offers| offers.load_session)?;
        let cwd_path = sage_core::win32_path::simplified(&self.workspace_root);
        let cwd = cwd_path.to_str().or_operation()?;
        let value = self
            .handshake
            .load_session(external_session_id.as_str(), cwd, &additional)
            .or_operation()?;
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

    fn begin_session_open(
        &self,
        offered: impl FnOnce(&CapabilitySnapshotV1) -> bool,
    ) -> Result<Vec<String>, AdapterRuntimeError> {
        if !self.capabilities.as_ref().is_some_and(offered) || self.active.is_some() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        if !self.supports_additional_directories {
            return Ok(Vec::new());
        }
        Ok(self
            .additional_roots
            .iter()
            .filter_map(|root| {
                sage_core::win32_path::simplified(root)
                    .to_str()
                    .map(str::to_owned)
            })
            .collect())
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
            Err(StandardAcpHandshakeError::SessionUnread) => return self.open_session_again(),
            accepted => accepted
                .map_err(handshake_error)
                .and_then(|id| ExternalId::new("externalSessionId", id).or_frame())?,
        };
        let result = value.get("result").unwrap_or(&Value::Null);
        let config = parse_session_config(result, None);
        self.config_hydrating =
            config.config_options.as_slice().is_empty() && config.modes.is_none();
        if expected_id.is_none() {
            let default = config.confirmed_model.as_ref();
            self.default_model = default.and_then(|model| {
                sage_acp_protocol::session_config::ConfigId::new("value", model.id.as_str()).ok()
            });
        }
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
            PendingRequest::LoadSession { expected_id }
            | PendingRequest::ResumeSession { expected_id } => Some(expected_id.as_str()),
            _ => None,
        })
    }
}
