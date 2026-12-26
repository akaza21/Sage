use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent as SharedEvent, AdapterRuntimeError, OrAdapterError,
};
use sage_acp_protocol::{
    intent::{ExternalId, ModelId, session_event::SessionScopedEvent},
    session_config::{
        ConfigId, ConfigIntent, ConfigKind, ConfigMutation, ConfigValue, SessionConfig,
    },
};

use super::config_parse::{
    MAX_STANDARD_ACP_CONFIG_OPTIONS, all_choices, build_validated_config, count_model_choices,
    derive_confirmed_effort, derive_confirmed_model, extract_available_modes, find_option, is_kind,
    mode_escalation_disallowed, parse_config_options_array, selection,
};
use super::{PendingRequest, StandardAcpRuntime, telling};

pub(super) const DEFAULT_SENTINEL: &str = "Default";

pub(super) fn model_option_choice(
    config: &SessionConfig,
    requested: &str,
) -> Option<(String, bool)> {
    let option = find_option(&config.config_options, "model")?;
    let (current, choices) = selection(option)?;
    (requested != DEFAULT_SENTINEL && all_choices(choices).any(|c| c.value.as_str() == requested))
        .then(|| (option.id.as_str().to_owned(), current.as_str() == requested))
}

impl StandardAcpRuntime {
    pub(super) fn install_session_config(&mut self, config: SessionConfig) {
        self.current_mode_id = config.current_mode().map(str::to_owned);
        self.available_modes = extract_available_modes(&config);
        if self.profile.capability_ceiling.dynamic_config
            && let Some(caps) = &mut self.capabilities
        {
            caps.config_count =
                u16::try_from(config.config_options.as_slice().len().min(16)).unwrap_or(0);
            caps.model_count = u16::try_from(count_model_choices(&config).min(128)).unwrap_or(0);
        }
        self.session_config = Some(config);
    }

    pub(super) fn effective_model_id(&self) -> Option<ModelId> {
        let model = self.session_config.as_ref()?.confirmed_model.as_ref()?;
        ModelId::new("modelId", model.id.as_str()).ok()
    }

    pub(super) fn configure_session(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if intent.owner.session_id != self.session_id
            || intent.owner.runtime_epoch != self.runtime_epoch
            || self.config_pending
            || self.delivery_unknown.is_some()
            || self.close_pending
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let active = self.active.as_ref().or_operation()?;
        let config = self.session_config.as_ref().or_operation()?;
        if active.turn.is_some() && config.changes_mode(&intent.mutation) {
            return Err(AdapterRuntimeError::Operation);
        }
        let session_id = active.external_id.as_str();
        let (pending, method, params) = match &intent.mutation {
            ConfigMutation::Mode(mode_id) => {
                let (method, params) = mode_change(session_id, Some(config), mode_id.as_str());
                let pending = match mode_only_option_id(config, mode_id.as_str()) {
                    Some(config_id) => PendingRequest::SetConfigOption {
                        config_id,
                        value: ConfigValue::Select {
                            value: mode_id.clone(),
                        },
                    },
                    None => {
                        config.validate_mode(mode_id.as_str()).or_operation()?;
                        PendingRequest::SetConfigMode {
                            mode_id: mode_id.clone(),
                        }
                    }
                };
                (pending, method, params)
            }
            ConfigMutation::Option { config_id, value } => {
                if matches!(value, ConfigValue::Select { value } if value.as_str() == DEFAULT_SENTINEL)
                {
                    return Ok(None);
                }
                config
                    .validate_value(config_id.as_str(), value)
                    .or_operation()?;
                let wire_value = match value {
                    ConfigValue::Select { value } => json!(value.as_str()),
                    ConfigValue::Boolean { value } => json!(value),
                };
                let (method, params) = option_change(session_id, config_id.as_str(), wire_value);
                let pending = PendingRequest::SetConfigOption {
                    config_id: config_id.as_str().to_owned(),
                    value: value.clone(),
                };
                (pending, method, params)
            }
        };
        let egress = self.request(pending, method, params)?;
        self.config_pending = true;
        Ok(Some(egress))
    }

    pub(super) fn set_config_option_response(
        &mut self,
        value: Value,
        config_id: String,
        applied: ConfigValue,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.config_pending = false;
        let result = expect_config_result(&value)?;
        let model_changed = if let Some(options) = result.get("configOptions") {
            self.apply_config_options_value(options, false)?
        } else {
            self.apply_local_option_value(&config_id, &applied)
        };
        let ext = self.active.as_ref().map(|a| a.external_id.clone());
        self.batch_with_model(SharedEvent::Absorbed, ext, model_changed)
    }

    pub(super) fn set_config_mode_response(
        &mut self,
        value: Value,
        mode_id: ConfigId,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.config_pending = false;
        expect_config_result(&value)?;
        self.apply_current_mode_update(mode_id.as_str())?;
        telling(SharedEvent::Absorbed)
    }

    pub(super) fn initial_model_response(
        &mut self,
        value: Value,
        external_id: ExternalId,
        loaded: bool,
        model_id: ModelId,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let result = expect_config_result(&value)?;
        if let Some(options) = result.get("configOptions") {
            self.apply_config_options_value(options, false)?;
        } else if let Ok(selected) = ConfigId::new("configValue", model_id.as_str())
            && let Some((opt_id, _)) = self
                .session_config
                .as_ref()
                .and_then(|c| model_option_choice(c, model_id.as_str()))
        {
            self.apply_local_option_value(&opt_id, &ConfigValue::Select { value: selected });
        }
        let ready = SharedEvent::SessionReady {
            id: self.session_identity(external_id.clone()),
            loaded,
        };
        let effective = self.effective_model_id();
        self.batch_with_model(ready, Some(external_id), effective)
    }

    pub(super) fn handle_config_option_update(
        &mut self,
        value: &Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let external_id = self.active_id_for_update(value)?;
        let Some(options) = value.pointer("/params/update/configOptions") else {
            return telling(SharedEvent::Absorbed);
        };
        let model_changed = self.apply_config_options_value(options, true)?;
        self.batch_with_model(SharedEvent::Absorbed, Some(external_id), model_changed)
    }

    pub(super) fn handle_current_mode_update(
        &mut self,
        value: &Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.active_id_for_update(value)?;
        let mode_id = value
            .pointer("/params/update/currentModeId")
            .or_else(|| value.pointer("/params/update/modeId"))
            .and_then(Value::as_str);
        if let Some(mode_id) = mode_id {
            self.check_unsolicited_mode_change(mode_id)?;
            self.apply_current_mode_update(mode_id)?;
        }
        telling(SharedEvent::Absorbed)
    }

    pub(super) fn active_id_for_update(
        &self,
        value: &Value,
    ) -> Result<ExternalId, AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        if value["params"]["sessionId"].as_str() != Some(active.external_id.as_str()) {
            return Err(AdapterRuntimeError::Frame);
        }
        Ok(active.external_id.clone())
    }

    pub(super) fn batch_with_model(
        &self,
        first: SharedEvent,
        external_id: Option<ExternalId>,
        model: Option<ModelId>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let mut events = vec![first];
        if let (Some(ext), Some(model_id)) = (external_id, model) {
            events.push(SharedEvent::Session {
                id: self.session_identity(ext),
                event: SessionScopedEvent::TurnModel { model_id },
            });
        }
        AdapterBatch::new(events, Vec::new())
    }

    pub(super) fn apply_config_options_value(
        &mut self,
        options_value: &Value,
        unsolicited: bool,
    ) -> Result<Option<ModelId>, AdapterRuntimeError> {
        if !options_value.is_array() {
            return Err(AdapterRuntimeError::Frame);
        }
        let known = self.session_config.as_ref();
        let modes = known.and_then(|config| config.modes.clone());
        let mut options = parse_config_options_array(options_value);
        if !options.iter().any(|option| is_kind(option, "model"))
            && options.len() < MAX_STANDARD_ACP_CONFIG_OPTIONS
        {
            options.extend(known.and_then(|c| find_option(&c.config_options, "model").cloned()));
        }
        let next = build_validated_config(modes, options, None);
        if unsolicited && let Some(next_mode) = next.current_mode() {
            self.check_unsolicited_mode_change(next_mode)?;
        }
        Ok(self.adopt_config(next))
    }

    fn adopt_config(&mut self, config: SessionConfig) -> Option<ModelId> {
        let previous = self
            .session_config
            .as_mut()
            .and_then(|config| config.confirmed_model.take());
        self.config_hydrating = false;
        self.install_session_config(config);
        self.effective_model_id()
            .filter(|model| previous.is_none_or(|known| known.id.as_str() != model.as_str()))
    }

    fn check_unsolicited_mode_change(&self, next_mode: &str) -> Result<(), AdapterRuntimeError> {
        if !self.profile.mode_governed_access || self.in_flight_mode_target() == Some(next_mode) {
            return Ok(());
        }
        match self.current_mode_id.as_deref() {
            Some(prev) if mode_escalation_disallowed(prev, next_mode) => {
                Err(AdapterRuntimeError::Frame)
            }
            _ => Ok(()),
        }
    }

    fn in_flight_mode_target(&self) -> Option<&str> {
        if let Some(pending) = &self.pending_prompt {
            return Some(pending.mode_id.as_str());
        }
        self.pending.values().find_map(|req| match req {
            PendingRequest::SetConfigMode { mode_id } => Some(mode_id.as_str()),
            PendingRequest::SetConfigOption {
                config_id,
                value: ConfigValue::Select { value },
            } if self.is_mode_config_id(config_id) => Some(value.as_str()),
            _ => None,
        })
    }

    fn is_mode_config_id(&self, id: &str) -> bool {
        id == "mode"
            || self.session_config.as_ref().is_some_and(|config| {
                let mut options = config.config_options.as_slice().iter();
                options.any(|option| option.id.as_str() == id && is_kind(option, "mode"))
            })
    }

    pub(super) fn apply_current_mode_update(
        &mut self,
        mode_id: &str,
    ) -> Result<(), AdapterRuntimeError> {
        let id = ConfigId::new("modeId", mode_id).or_frame()?;
        if let Some(mut config) = self.session_config.clone() {
            if config.modes.is_some() && config.set_current_mode(id.clone()).is_ok() {
                self.config_hydrating = false;
                self.install_session_config(config);
                return Ok(());
            }
            if let Some(opt_id) = mode_only_option_id(&config, mode_id) {
                self.apply_local_option_value(&opt_id, &ConfigValue::Select { value: id });
                return Ok(());
            }
        }
        self.current_mode_id = Some(mode_id.to_owned());
        Ok(())
    }

    fn apply_local_option_value(
        &mut self,
        config_id: &str,
        applied: &ConfigValue,
    ) -> Option<ModelId> {
        let mut config = self.session_config.clone()?;
        for option in config.config_options.as_mut_slice() {
            if option.id.as_str() == config_id {
                match (&mut option.kind, applied) {
                    (ConfigKind::Select { current_value, .. }, ConfigValue::Select { value }) => {
                        *current_value = value.clone()
                    }
                    (ConfigKind::Boolean { current_value }, ConfigValue::Boolean { value }) => {
                        *current_value = *value
                    }
                    _ => {}
                }
            }
        }
        config.follow_mode_option();
        config.confirmed_model = derive_confirmed_model(&config.config_options, None);
        config.confirmed_effort = derive_confirmed_effort(&config.config_options);
        config.validate().ok()?;
        self.adopt_config(config)
    }
}

pub(super) fn expect_config_result(value: &Value) -> Result<&Value, AdapterRuntimeError> {
    if value.get("error").is_some() {
        return Err(AdapterRuntimeError::ConfigMutationRejected);
    }
    value.get("result").filter(|v| v.is_object()).or_frame()
}

pub(super) fn mode_only_option_id(config: &SessionConfig, mode_id: &str) -> Option<String> {
    if config.modes.is_some() {
        return None;
    }
    let opt = find_option(&config.config_options, "mode")?;
    let val = ConfigId::new("modeId", mode_id).ok()?;
    config
        .validate_value(opt.id.as_str(), &ConfigValue::Select { value: val })
        .ok()?;
    Some(opt.id.as_str().to_owned())
}

pub(super) fn mode_change(
    session_id: &str,
    config: Option<&SessionConfig>,
    mode_id: &str,
) -> (&'static str, Value) {
    match config.and_then(|config| mode_only_option_id(config, mode_id)) {
        Some(config_id) => option_change(session_id, &config_id, json!(mode_id)),
        None => (
            "session/set_mode",
            json!({"sessionId": session_id, "modeId": mode_id}),
        ),
    }
}

pub(super) fn option_change(
    session_id: &str,
    config_id: &str,
    value: Value,
) -> (&'static str, Value) {
    (
        "session/set_config_option",
        json!({"sessionId": session_id, "configId": config_id, "value": value}),
    )
}
