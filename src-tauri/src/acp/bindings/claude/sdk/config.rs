//! Claude Code reports its models (with each model's effort levels) and the starting
//! permission mode in the `initialize` reply, and the effective model and effort in
//! `get_settings`.

use serde_json::{Value, json};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    session_config::{
        Choice, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions, Label, Mode, Modes,
        SessionConfig,
    },
};

/// Permission modes Claude Code switches between with `set_permission_mode`.
/// `bypassPermissions` is only entered on an explicit user grant after launch.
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
/// The effort value that leaves the level to Claude Code.
pub(super) const DEFAULT_EFFORT: &str = DEFAULT;

#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct SessionSettings {
    models: Vec<Value>,
    pub(super) mode: String,
    pub(super) model: String,
    pub(super) effort: String,
}

impl SessionSettings {
    /// A starting mode outside the picker (or `bypassPermissions` at startup)
    /// is refused rather than shown as another.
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
        // A session launched with an alias Claude Code does not list still
        // runs that model, so the picker keeps it as the current choice.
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

    /// `default` clears the override.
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
        config.validate()?;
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

/// The session's effort option: Default, then `levels`, set to `current`.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> SessionSettings {
        SessionSettings::from_initialize(
            &json!({
                "current_permission_mode": "default",
                "models": [
                    {"value":"default","displayName":"Default (recommended)","description":"Opus"},
                    {"value":"sonnet","displayName":"Sonnet","description":"Sonnet","supportsEffort":true,"supportedEffortLevels":["low","high"]},
                    {"value":"haiku","displayName":"Haiku","description":"Fast"}
                ]
            }),
            None,
        )
        .unwrap()
    }

    #[test]
    fn session_config_offers_modes_models_and_the_current_models_effort_levels() {
        let config = settings().session_config().unwrap();
        assert_eq!(config.modes.unwrap().current_mode_id.as_str(), "default");
        let options = config.config_options.as_slice();
        let ids: Vec<_> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["mode", "model", "effort"]);
        let ConfigKind::Select {
            options: Choices::Flat(efforts),
            ..
        } = &options[2].kind
        else {
            panic!("select option");
        };
        let effort_values: Vec<_> = efforts
            .as_slice()
            .iter()
            .map(|c| c.value.as_str())
            .collect();
        assert_eq!(effort_values, ["default", "low", "high"]);
        let ConfigKind::Select {
            options: Choices::Flat(models),
            ..
        } = &options[1].kind
        else {
            panic!("model option");
        };
        assert_eq!(models.as_slice()[1].name.as_str(), "Haiku");
    }

    #[test]
    fn a_model_without_effort_drops_the_effort_option_and_resets_the_level() {
        let mut settings = settings();
        settings.effort = "high".into();
        settings.select_model("haiku");
        assert_eq!(settings.effort, "default");
        let options = settings.config_options().unwrap();
        assert_eq!(options.as_slice().len(), 2);
    }

    #[test]
    fn every_access_mode_selects_a_mode_this_binding_offers() {
        let offered = |mode: &str| settings().has_mode(mode);
        for mode in crate::acp::core::access_policy::CLAUDE_SDK_ACCESS_MODES {
            assert!(offered(mode.session_mode), "{}", mode.session_mode);
        }
        assert!(offered("bypassPermissions"));
        assert!(!offered("dontAsk"));
    }

    #[test]
    fn a_launch_alias_claude_code_does_not_list_stays_the_current_model() {
        let reply = json!({
            "current_permission_mode": "default",
            "models": [{"value":"default","displayName":"Default (recommended)"}],
        });
        let settings = SessionSettings::from_initialize(&reply, Some("sonnet")).unwrap();
        let options = settings.config_options().unwrap();
        let ConfigKind::Select {
            current_value,
            options: Choices::Flat(models),
        } = &options.as_slice()[1].kind
        else {
            panic!("model option");
        };
        assert_eq!(current_value.as_str(), "sonnet");
        let values: Vec<_> = models
            .as_slice()
            .iter()
            .map(|o| (o.value.as_str(), o.name.as_str()))
            .collect();
        assert_eq!(values, [("sonnet", "Sonnet")]);
        assert!(!settings.has_model("default"));
        assert!(settings.has_model("sonnet"));
    }

    #[test]
    fn a_starting_mode_outside_the_picker_is_refused() {
        let reply = |mode: &str| json!({"current_permission_mode": mode});
        assert!(SessionSettings::from_initialize(&reply("bypassPermissions"), None).is_none());
        let settings = SessionSettings::from_initialize(&reply("plan"), Some("opus")).unwrap();
        assert_eq!(
            (settings.mode.as_str(), settings.model.as_str()),
            ("plan", "opus")
        );
    }
}
