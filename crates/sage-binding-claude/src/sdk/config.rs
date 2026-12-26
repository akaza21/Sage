use serde_json::{Value, json};

use sage_acp_core::{CLAUDE_SDK_ACCESS_MODES as MODES, MessageFields};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    session_config::{
        Choice, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions, Label, Mode, Modes,
        SessionConfig, SessionConfigError,
    },
};

pub(super) const MODE_ID: &str = "mode";
pub(super) const MODEL_ID: &str = "model";
pub(super) const EFFORT_ID: &str = "effort";
const DEFAULT: &str = "default";
pub(super) const DEFAULT_EFFORT: &str = DEFAULT;

#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct SessionSettings {
    models: Vec<Value>,
    pub(super) mode: String,
    pub(super) model: String,
    pub(super) effort: String,
}

fn is_mode(mode: &str) -> bool {
    MODES.iter().any(|native| native.session_mode == mode)
}

pub(super) fn is_default(model: &Value) -> bool {
    let named = |name: &str| name.eq_ignore_ascii_case("Default (recommended)");
    model.text("value") == Some(DEFAULT) || model.text("displayName").is_some_and(named)
}

pub(super) fn efforts(model: &Value) -> impl Iterator<Item = &str> {
    let levels = model.list("supportedEffortLevels");
    levels
        .filter(|_| model.flag("supportsEffort") == Some(true))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

impl SessionSettings {
    pub(super) fn from_initialize(reply: &Value, launch_model: Option<&str>) -> Option<Self> {
        let mut models = reply.list("models").cloned().unwrap_or_default();
        models.retain(|entry| !is_default(entry));
        let first_concrete = models.iter().find_map(|entry| entry.text("value"));
        let model = launch_model
            .filter(|value| !value.eq_ignore_ascii_case(DEFAULT))
            .or(first_concrete.filter(|value| !value.is_empty()))
            .unwrap_or(DEFAULT)
            .to_owned();
        if !models
            .iter()
            .any(|entry| entry.text("value") == Some(&model))
        {
            models.push(json!({"value": &model, "displayName": capitalized(&model)}));
        }
        let mode = reply.text("current_permission_mode").unwrap_or(DEFAULT);
        let startup_allowed = mode != "bypassPermissions" && is_mode(mode);
        startup_allowed.then(|| Self {
            models,
            mode: mode.to_owned(),
            model,
            effort: DEFAULT.to_owned(),
        })
    }

    pub(super) fn has_mode(&self, mode: &str) -> bool {
        is_mode(mode)
    }

    pub(super) fn has_model(&self, model: &str) -> bool {
        self.model_entry(model).is_some()
    }

    pub(super) fn has_effort(&self, effort: &str) -> bool {
        effort == DEFAULT || self.effort_levels().any(|level| level == effort)
    }

    pub(super) fn select_model(&mut self, model: &str) {
        self.model = model.to_owned();
        if !self.has_effort(&self.effort.clone()) {
            self.effort = DEFAULT.to_owned();
        }
    }

    pub(super) fn effort_setting(effort: &str) -> Value {
        if effort == DEFAULT {
            Value::Null
        } else {
            effort.into()
        }
    }

    pub(super) fn session_config(&self) -> Result<SessionConfig, SessionConfigError> {
        let available_modes = MODES
            .iter()
            .map(|native| {
                Ok(Mode {
                    id: ConfigId::new("modeId", native.session_mode)?,
                    name: Label::new("modeName", native.id.label())?,
                    description: Some(SafeText::new("modeDescription", native.description)?),
                })
            })
            .collect::<Result<Vec<_>, SessionConfigError>>()?;
        let modes = Modes {
            current_mode_id: ConfigId::new("currentModeId", &self.mode)?,
            available_modes: BoundedVec::new("availableModes", available_modes)?,
        };
        let config = SessionConfig {
            modes: Some(modes),
            config_options: self.config_options()?,
            confirmed_model: None,
            confirmed_effort: None,
            unreported: Default::default(),
        };
        config.validate()?;
        Ok(config)
    }

    pub(super) fn config_options(&self) -> Result<ConfigOptions, SessionConfigError> {
        let mode_choices = MODES
            .iter()
            .map(|native| {
                choice(
                    native.session_mode,
                    native.id.label(),
                    Some(native.description),
                )
            })
            .collect::<Result<Vec<_>, SessionConfigError>>()?;
        let model_choices = self
            .models
            .iter()
            .filter_map(|model| {
                let value = model.get("value")?.as_str()?;
                let name = model.text("displayName").or_else(|| model.text("value"))?;
                let description = model.text("description").unwrap_or_default();
                Some(choice(value, name, Some(description)))
            })
            .collect::<Result<Vec<_>, SessionConfigError>>()?;
        let mut options = vec![
            select_option(
                MODE_ID,
                "Mode",
                "Session permission mode",
                "mode",
                &self.mode,
                mode_choices,
            )?,
            select_option(
                MODEL_ID,
                "Model",
                "AI model to use",
                "model",
                &self.model,
                model_choices,
            )?,
        ];
        if self.effort_levels().next().is_some() {
            options.push(effort_option(self.effort_levels(), &self.effort)?);
        }
        Ok(ConfigOptions::new("configOptions", options)?)
    }

    fn model_entry(&self, model: &str) -> Option<&Value> {
        self.models
            .iter()
            .find(|entry| entry.text("value") == Some(model))
    }

    fn effort_levels(&self) -> impl Iterator<Item = &str> {
        self.model_entry(&self.model).into_iter().flat_map(efforts)
    }
}

pub(super) fn effort_option<'a>(
    levels: impl Iterator<Item = &'a str>,
    current: &str,
) -> Result<ConfigOption, SessionConfigError> {
    let efforts = std::iter::once(DEFAULT)
        .chain(levels)
        .map(|level| choice(level, &capitalized(level), None))
        .collect::<Result<Vec<_>, SessionConfigError>>()?;
    select_option(
        EFFORT_ID,
        "Effort",
        "Available effort levels for this model",
        "thought_level",
        current,
        efforts,
    )
}

fn choice(
    value: &str,
    name: &str,
    description: Option<&str>,
) -> Result<Choice, SessionConfigError> {
    Ok(Choice {
        value: ConfigId::new("configValue", value)?,
        name: Label::new("configChoiceName", name)?,
        description: description
            .map(|text| SafeText::new("configDescription", text))
            .transpose()?,
    })
}

fn select_option(
    id: &str,
    name: &str,
    description: &str,
    category: &str,
    current: &str,
    choices: Vec<Choice>,
) -> Result<ConfigOption, SessionConfigError> {
    Ok(ConfigOption {
        id: ConfigId::new("configId", id)?,
        name: Label::new("configName", name)?,
        description: Some(SafeText::new("configDescription", description)?),
        category: Some(ConfigId::new("configCategory", category)?),
        default_value: None,
        kind: ConfigKind::Select {
            current_value: ConfigId::new("currentValue", current)?,
            options: Choices::Flat(BoundedVec::new("configChoices", choices)?),
        },
    })
}

fn capitalized(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
