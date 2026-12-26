use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent as SharedEvent, AdapterRuntimeError, MessageFields,
    OrAdapterError,
};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        CapabilitySnapshotV1, ExternalId, ModelId, RewindCapability, offers_prompt_capability,
    },
    session_config::SessionConfig,
};
use sage_core::win32_path::simplified;

use super::super::{
    StandardAcpHandshakeError, StandardAcpProfile, translator::StandardAcpTranslator,
};
use super::{
    ActiveSession, PendingRequest, StandardAcpRuntime,
    config::{DEFAULT_SENTINEL, option_change},
    config_parse::{all_choices, find_option, parse_session_config, selection},
    ingress::handshake_error,
    map_translation, sending,
};

#[derive(Debug, Clone)]
pub(super) enum SessionOpen {
    New {
        root: String,
        model: Option<ModelId>,
    },
    Resume {
        external_session_id: ExternalId,
        root: String,
        model: Option<ModelId>,
    },
    Load {
        external_session_id: ExternalId,
    },
}

pub(super) fn model_option_choice(
    config: &SessionConfig,
    requested: &str,
) -> Option<(String, bool)> {
    let option = find_option(&config.config_options, "model")?;
    let (current, choices) = selection(option)?;
    (requested != DEFAULT_SENTINEL && all_choices(choices).any(|c| c.value.as_str() == requested))
        .then(|| (option.id.as_str().to_owned(), current.as_str() == requested))
}

pub(super) fn negotiate_initialize_capabilities(
    profile: &StandardAcpProfile,
    value: &Value,
) -> Result<(CapabilitySnapshotV1, bool), AdapterRuntimeError> {
    let ceiling = profile.capability_ceiling;
    let agent_caps = value.pointer("/result/agentCapabilities");
    let session_offers = |name: &str| {
        agent_caps
            .and_then(|caps| caps.get("sessionCapabilities")?.get(name))
            .is_some_and(Value::is_object)
    };
    let load_session = ceiling.load_session
        && (agent_caps.and_then(|caps| caps.flag("loadSession")) == Some(true)
            || session_offers("load"));
    let resume_session = ceiling.resume_session && session_offers("resume");
    let capabilities = CapabilitySnapshotV1 {
        resume_session,
        load_session,
        close_session: profile.close_characterised || session_offers("close"),
        rewind: RewindCapability::latest_fork(false),
        native_session_import: ceiling.native_session_import
            && session_offers("list")
            && (load_session || resume_session),
        active_turn_steer: ceiling.active_turn_steer,
        child_transcript_read: ceiling.collaboration_event_projection,
        collaboration_event_projection: ceiling.collaboration_event_projection,
        prompt_resources: offers_prompt_capability(value, "embeddedContext"),
        prompt_images: ceiling.prompt_images && offers_prompt_capability(value, "image"),
        ..CapabilitySnapshotV1::new(RequiredText::new("protocolVersion", "1").or_frame()?)
    };
    Ok((capabilities, session_offers("additionalDirectories")))
}

impl StandardAcpRuntime {
    pub(super) fn open_session(
        &mut self,
        open: SessionOpen,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require(|offers| match open {
            SessionOpen::New { .. } => offers.new_session,
            SessionOpen::Resume { .. } => offers.resume_session,
            SessionOpen::Load { .. } => offers.load_session,
        })?;
        if self.active.is_some() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let additional: Vec<String> = self
            .additional_roots
            .iter()
            .filter(|_| self.supports_additional_directories)
            .filter_map(|root| simplified(root).to_str().map(str::to_owned))
            .collect();
        let workspace = self.workspace_dir();
        let (method, session, root) = match &open {
            SessionOpen::New { root, .. } => ("session/new", None, Some(root)),
            SessionOpen::Resume {
                external_session_id,
                root,
                ..
            } => ("session/resume", Some(external_session_id), Some(root)),
            SessionOpen::Load {
                external_session_id,
            } => (
                "session/load",
                Some(external_session_id),
                workspace.as_ref(),
            ),
        };
        let root = root.or_operation()?;
        RequiredText::<16_384>::new("nativeRoot", root.as_str()).or_operation()?;
        let frame = self
            .handshake
            .open_session(method, session.map(ExternalId::as_str), root, &additional)
            .or_operation()?;
        let pending = PendingRequest::OpenSession {
            expected_id: session.cloned(),
            loaded: matches!(open, SessionOpen::Load { .. }),
        };
        let egress = self.reserve(pending, frame)?;
        if let SessionOpen::New { model, .. } | SessionOpen::Resume { model, .. } = &open {
            self.pending_initial_model = model.clone();
        }
        self.sign_in.pending_open = Some(open);
        Ok(egress)
    }

    pub(super) fn workspace_dir(&self) -> Option<String> {
        simplified(&self.workspace_root).to_str().map(str::to_owned)
    }

    pub(super) fn finish_session_open(
        &mut self,
        value: Value,
        loaded: bool,
        expected_id: Option<ExternalId>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let expected_id = expected_id.as_ref().map(ExternalId::as_str);
        let external_id = match self.handshake.accept_session(&value, expected_id) {
            Err(StandardAcpHandshakeError::SignInRequired)
                if self.profile.authenticate_on_auth_required =>
            {
                self.pending_initial_model = None;
                return self.sign_in_required();
            }
            accepted => accepted
                .map_err(handshake_error)
                .and_then(|id| ExternalId::new("externalSessionId", id).or_frame())?,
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
            coalescer: Default::default(),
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
            let (method, params) = option_change(
                external_id.as_str(),
                &config_id,
                requested_model.as_str().into(),
            );
            let pending = PendingRequest::InitialModel {
                external_id,
                loaded,
                model_id: requested_model,
            };
            return sending(self.request(pending, method, params)?);
        }

        let ready = SharedEvent::SessionReady {
            id: self.session_identity(external_id.clone()),
            loaded,
        };
        self.batch_with_model(ready, Some(external_id), self.effective_model_id())
    }

    pub(super) fn loading_session_id(&self) -> Option<&str> {
        self.pending.values().find_map(|pending| match pending {
            PendingRequest::OpenSession { expected_id, .. } => {
                expected_id.as_ref().map(ExternalId::as_str)
            }
            _ => None,
        })
    }
}
