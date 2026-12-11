use serde_json::{Value, json};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    session_config::{
        Choice, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions, Label, Mode, Modes,
        SessionConfig,
    },
};

const MODES: [(&str, &str, &str); 5] = [
    ("default", "Manual", "Always ask before making changes"),
    (
        "acceptEdits",
        "Accept edits",
        "Automatically accept all file edits",
    ),
    ("plan", "Plan", "Create a plan before making changes"),
    ("auto", "Auto", "Claude handles permission decisions"),
    (
        "bypassPermissions",
        "Bypass permissions",
        "Runs all tools and commands without asking. No filesystem sandbox.",
    ),
];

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

impl SessionSettings {
    pub(super) fn from_initialize(reply: &Value, launch_model: Option<&str>) -> Option<Self> {
        let mut models = reply
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        models.retain(|entry| {
            let value = entry.get("value").and_then(Value::as_str);
            let name = entry.get("displayName").and_then(Value::as_str);
            value != Some(DEFAULT)
                && !name.is_some_and(|n| n.eq_ignore_ascii_case("Default (recommended)"))
        });
        let first_concrete = models
            .iter()
            .find_map(|entry| entry.get("value").and_then(Value::as_str))
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let model = launch_model
            .filter(|value| !value.eq_ignore_ascii_case(DEFAULT))
            .map(str::to_owned)
            .or(first_concrete)
            .unwrap_or_else(|| DEFAULT.to_owned());
        if !models
            .iter()
            .any(|entry| entry.get("value").and_then(Value::as_str) == Some(model.as_str()))
        {
            models.push(json!({"value": &model, "displayName": capitalized(&model)}));
        }
        let mode = reply
            .get("current_permission_mode")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT);
        let startup_allowed =
            mode != "bypassPermissions" && MODES.iter().any(|(id, ..)| *id == mode);
        let effort = DEFAULT.to_owned();
        startup_allowed.then(move || Self {
            models,
            mode: mode.to_owned(),
            model,
            effort,
        })
    }

    pub(super) fn has_mode(&self, mode: &str) -> bool {
        MODES.iter().any(|(id, ..)| *id == mode)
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

    pub(super) fn session_config(&self) -> Result<SessionConfig, String> {
        let available_modes = MODES
            .into_iter()
            .map(|(id, name, description)| {
                Ok(Mode {
                    id: ConfigId::new("modeId", id).map_err(|e| e.to_string())?,
                    name: Label::new("modeName", name).map_err(|e| e.to_string())?,
                    description: Some(
                        SafeText::new("modeDescription", description).map_err(|e| e.to_string())?,
                    ),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let modes = Modes {
            current_mode_id: ConfigId::new("currentModeId", &self.mode)
                .map_err(|e| e.to_string())?,
            available_modes: BoundedVec::new("availableModes", available_modes)
                .map_err(|e| e.to_string())?,
        };
        let config = SessionConfig {
            modes: Some(modes),
            config_options: self.config_options()?,
            confirmed_model: None,
            confirmed_effort: None,
            unreported: Default::default(),
        };
        config.validate().map_err(|e| e.to_string())?;
        Ok(config)
    }

    pub(super) fn config_options(&self) -> Result<ConfigOptions, String> {
        let mode_choices = MODES
            .into_iter()
            .map(|(id, name, description)| {
                choice(id, name, (!description.is_empty()).then_some(description))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let model_choices = self
            .models
            .iter()
            .filter_map(|model| {
                let value = model.get("value")?.as_str()?;
                let name = model
                    .get("displayName")
                    .and_then(Value::as_str)
                    .or_else(|| model.get("value").and_then(Value::as_str))?;
                let description = model
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some(choice(value, name, Some(description)))
            })
            .collect::<Result<Vec<_>, String>>()?;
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
        ConfigOptions::new("configOptions", options).map_err(|e| e.to_string())
    }

    fn model_entry(&self, model: &str) -> Option<&Value> {
        self.models
            .iter()
            .find(|entry| entry.get("value").and_then(Value::as_str) == Some(model))
    }

    pub(super) fn effort_levels(&self) -> impl Iterator<Item = &str> {
        self.model_entry(&self.model)
            .filter(|entry| entry.get("supportsEffort").and_then(Value::as_bool) == Some(true))
            .and_then(|entry| entry.get("supportedEffortLevels"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    }
}

pub(super) fn effort_option<'a>(
    levels: impl Iterator<Item = &'a str>,
    current: &str,
) -> Result<ConfigOption, String> {
    let efforts = std::iter::once(DEFAULT)
        .chain(levels)
        .map(|level| {
            let title = capitalized(level);
            choice(level, &title, None)
        })
        .collect::<Result<Vec<_>, String>>()?;
    select_option(
        EFFORT_ID,
        "Effort",
        "Available effort levels for this model",
        "thought_level",
        current,
        efforts,
    )
}

fn choice(value: &str, name: &str, description: Option<&str>) -> Result<Choice, String> {
    Ok(Choice {
        value: ConfigId::new("configValue", value).map_err(|e| e.to_string())?,
        name: Label::new("configChoiceName", name).map_err(|e| e.to_string())?,
        description: description
            .map(|text| SafeText::new("configDescription", text).map_err(|e| e.to_string()))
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
) -> Result<ConfigOption, String> {
    Ok(ConfigOption {
        id: ConfigId::new("configId", id).map_err(|e| e.to_string())?,
        name: Label::new("configName", name).map_err(|e| e.to_string())?,
        description: Some(
            SafeText::new("configDescription", description).map_err(|e| e.to_string())?,
        ),
        category: Some(ConfigId::new("configCategory", category).map_err(|e| e.to_string())?),
        default_value: None,
        kind: ConfigKind::Select {
            current_value: ConfigId::new("currentValue", current).map_err(|e| e.to_string())?,
            options: Choices::Flat(
                BoundedVec::new("configChoices", choices).map_err(|e| e.to_string())?,
            ),
        },
    })
}

fn capitalized(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
