//! Pure bounded wire parsing for Standard ACP `SessionConfig` descriptors
//! (`modes`, `models`, and `configOptions`).

use std::collections::HashSet;

use serde_json::Value;

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    session_config::{
        Choice, ChoiceGroup, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions,
        ConfirmedModel, Label, Mode, Modes, SessionConfig,
    },
};

use super::super::sanitize::normalized_label_text;

pub(super) const MAX_STANDARD_ACP_CONFIG_OPTIONS: usize = 16;
pub(super) const MAX_STANDARD_ACP_CHOICES: usize = 96;
const MAX_STANDARD_ACP_LABEL_CHARS: usize = 256;

pub(super) fn parse_session_config(
    result: &Value,
    existing: Option<&SessionConfig>,
) -> SessionConfig {
    let modes = parse_modes(result.get("modes"))
        .or_else(|| existing.and_then(|config| config.modes.clone()));
    let mut options = result
        .get("configOptions")
        .map(parse_config_options_array)
        .unwrap_or_else(|| {
            existing
                .map(|config| config.config_options.as_slice().to_vec())
                .unwrap_or_default()
        });
    if !options.iter().any(is_model_option)
        && options.len() < MAX_STANDARD_ACP_CONFIG_OPTIONS
        && let Some(synthetic) = parse_models_as_option(result.get("models"))
    {
        options.push(synthetic);
    }
    build_validated_config(modes, options, result.get("models"))
}

pub(super) fn build_validated_config(
    modes: Option<Modes>,
    mut options: Vec<ConfigOption>,
    models_value: Option<&Value>,
) -> SessionConfig {
    loop {
        let config_options = ConfigOptions::new("configOptions", options.clone())
            .unwrap_or_else(|_| BoundedVec::default());
        let mut config = SessionConfig {
            modes: modes.clone(),
            confirmed_model: derive_confirmed_model(&config_options, models_value),
            confirmed_effort: derive_confirmed_effort(&config_options),
            config_options,
            unreported: BoundedVec::default(),
        };
        config.follow_mode_option();
        if config.validate().is_ok() {
            return config;
        }
        if options.pop().is_none() {
            return SessionConfig::default();
        }
    }
}

pub(super) fn is_model_option(option: &ConfigOption) -> bool {
    option
        .category
        .as_ref()
        .is_some_and(|c| c.as_str() == "model")
        || option.id.as_str() == "model"
}

pub(super) fn is_effort_option(option: &ConfigOption) -> bool {
    option
        .category
        .as_ref()
        .is_some_and(|c| c.as_str() == "thought_level")
        || option.id.as_str() == "thought_level"
}

pub(super) fn parse_config_options_array(value: &Value) -> Vec<ConfigOption> {
    let Some(raw) = value.as_array() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in raw {
        if out.len() >= MAX_STANDARD_ACP_CONFIG_OPTIONS {
            break;
        }
        if let Some(option) = parse_config_option(entry)
            && seen.insert(option.id.as_str().to_owned())
        {
            out.push(option);
        }
    }
    out
}

pub(super) fn derive_confirmed_model(
    options: &ConfigOptions,
    models_value: Option<&Value>,
) -> Option<ConfirmedModel> {
    if let Some(option) = options.as_slice().iter().find(|o| is_model_option(o))
        && let ConfigKind::Select {
            current_value,
            options,
        } = &option.kind
    {
        let name = all_choices(options)
            .find(|c| c.value == *current_value)
            .and_then(|c| RequiredText::new("confirmedModelName", c.name.as_str()).ok());
        return RequiredText::new("confirmedModelId", current_value.as_str())
            .ok()
            .map(|id| ConfirmedModel { id, name });
    }
    let current = models_value?
        .get("currentModelId")
        .and_then(Value::as_str)?;
    RequiredText::new("confirmedModelId", current)
        .ok()
        .map(|id| ConfirmedModel { id, name: None })
}

pub(super) fn derive_confirmed_effort(options: &ConfigOptions) -> Option<RequiredText<512>> {
    let option = options.as_slice().iter().find(|o| is_effort_option(o))?;
    let ConfigKind::Select { current_value, .. } = &option.kind else {
        return None;
    };
    RequiredText::new("confirmedEffort", current_value.as_str()).ok()
}

pub(super) fn extract_available_modes(config: &SessionConfig) -> Vec<String> {
    if let Some(modes) = &config.modes {
        return modes
            .available_modes
            .as_slice()
            .iter()
            .map(|m| m.id.as_str().to_owned())
            .collect();
    }
    config
        .config_options
        .as_slice()
        .iter()
        .find(|o| {
            o.category.as_ref().is_some_and(|c| c.as_str() == "mode") || o.id.as_str() == "mode"
        })
        .and_then(|o| match &o.kind {
            ConfigKind::Select { options, .. } => Some(
                all_choices(options)
                    .map(|c| c.value.as_str().to_owned())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

pub(super) fn count_model_choices(config: &SessionConfig) -> usize {
    config
        .config_options
        .as_slice()
        .iter()
        .find(|o| is_model_option(o))
        .map_or(0, |o| match &o.kind {
            ConfigKind::Select { options, .. } => all_choices(options).count(),
            _ => 0,
        })
}

pub(super) fn mode_escalation_disallowed(prev: &str, next: &str) -> bool {
    if prev == next {
        return false;
    }
    let rank = |mode: &str| match mode {
        "plan" => Some(0u8),
        "default" => Some(1),
        "accept-edits" => Some(2),
        "auto" => Some(3),
        _ => None,
    };
    !matches!((rank(prev), rank(next)), (Some(p), Some(n)) if n <= p)
}

pub(super) fn all_choices(choices: &Choices) -> Box<dyn Iterator<Item = &Choice> + '_> {
    match choices {
        Choices::Flat(flat) => Box::new(flat.as_slice().iter()),
        Choices::Grouped(groups) => Box::new(
            groups
                .as_slice()
                .iter()
                .flat_map(|g| g.options.as_slice().iter()),
        ),
    }
}

fn parse_modes(value: Option<&Value>) -> Option<Modes> {
    let obj = value?.as_object()?;
    let current_mode_id =
        ConfigId::new("currentModeId", obj.get("currentModeId")?.as_str()?).ok()?;
    let mut seen = HashSet::new();
    let modes: Vec<Mode> = obj
        .get("availableModes")?
        .as_array()?
        .iter()
        .take(MAX_STANDARD_ACP_CHOICES)
        .filter_map(|entry| {
            let (id, name, description) = parse_triple(entry, "id", "mode", &mut seen)?;
            Some(Mode {
                id,
                name,
                description,
            })
        })
        .collect();
    modes.iter().any(|m| m.id == current_mode_id).then(|| {
        Some(Modes {
            current_mode_id,
            available_modes: BoundedVec::new("availableModes", modes).ok()?,
        })
    })?
}

fn parse_config_option(entry: &Value) -> Option<ConfigOption> {
    let obj = entry.as_object()?;
    let id_str = obj.get("id")?.as_str()?;
    let id = ConfigId::new("configId", id_str).ok()?;
    let name = bounded_label(
        "configName",
        obj.get("name").and_then(Value::as_str).unwrap_or(id_str),
    )
    .ok()?;
    let description = parse_description(obj.get("description"), "configDescription");
    let category = obj
        .get("category")
        .and_then(Value::as_str)
        .and_then(|c| ConfigId::new("configCategory", c).ok());
    let kind = match obj.get("type").and_then(Value::as_str) {
        Some("select") => {
            let current_value =
                ConfigId::new("currentValue", obj.get("currentValue")?.as_str()?).ok()?;
            let options = parse_choices(obj.get("options")?, Some(&current_value))?;
            if !all_choices(&options).any(|c| c.value == current_value) {
                return None;
            }
            ConfigKind::Select {
                current_value,
                options,
            }
        }
        Some("boolean") => ConfigKind::Boolean {
            current_value: obj.get("currentValue")?.as_bool()?,
        },
        _ => return None,
    };
    Some(ConfigOption {
        id,
        name,
        description,
        category,
        default_value: None,
        kind,
    })
}

fn parse_choices(value: &Value, preferred: Option<&ConfigId>) -> Option<Choices> {
    let array = value.as_array()?;
    let mut seen_values = HashSet::new();
    if array
        .first()
        .is_some_and(|first| first.get("group").is_some())
    {
        let mut seen_groups = HashSet::new();
        let mut groups = Vec::new();
        let mut total = 0usize;
        for entry in array {
            if total >= MAX_STANDARD_ACP_CHOICES {
                break;
            }
            let Some((group, name, _)) =
                parse_triple(entry, "group", "choiceGroup", &mut seen_groups)
            else {
                continue;
            };
            let Some(raw_opts) = entry.get("options").and_then(Value::as_array) else {
                continue;
            };
            let mut choices = Vec::new();
            for opt in raw_opts {
                if total >= MAX_STANDARD_ACP_CHOICES {
                    break;
                }
                if let Some((value, name, description)) =
                    parse_triple(opt, "value", "choice", &mut seen_values)
                {
                    choices.push(Choice {
                        value,
                        name,
                        description,
                    });
                    total += 1;
                }
            }
            if !choices.is_empty()
                && let Ok(options) = BoundedVec::new("groupChoices", choices)
            {
                groups.push(ChoiceGroup {
                    group,
                    name,
                    options,
                });
            }
        }
        (!groups.is_empty())
            .then(|| {
                BoundedVec::new("choices", groups)
                    .ok()
                    .map(Choices::Grouped)
            })
            .flatten()
    } else {
        let choices = collect_flat_choices(array, "value", "choice", preferred);
        (!choices.is_empty())
            .then(|| BoundedVec::new("choices", choices).ok().map(Choices::Flat))
            .flatten()
    }
}

fn collect_flat_choices(
    raw: &[Value],
    id_key: &str,
    field: &'static str,
    preferred: Option<&ConfigId>,
) -> Vec<Choice> {
    let mut seen = HashSet::new();
    let mut choices: Vec<Choice> = Vec::new();
    let mut preferred_choice: Option<Choice> = None;
    for entry in raw {
        let Some((value, name, description)) = parse_triple(entry, id_key, field, &mut seen) else {
            continue;
        };
        let is_preferred = preferred.is_some_and(|target| target == &value);
        let choice = Choice {
            value,
            name,
            description,
        };
        if choices.len() < MAX_STANDARD_ACP_CHOICES {
            choices.push(choice);
        } else if is_preferred {
            preferred_choice = Some(choice);
            break;
        }
    }
    if let Some(active) = preferred_choice
        && !choices.iter().any(|c| c.value == active.value)
        && let Some(last) = choices.last_mut()
    {
        *last = active;
    }
    choices
}

fn parse_models_as_option(models: Option<&Value>) -> Option<ConfigOption> {
    let obj = models?.as_object()?;
    let current_value =
        ConfigId::new("currentModelId", obj.get("currentModelId")?.as_str()?).ok()?;
    let choices = collect_flat_choices(
        obj.get("availableModels")?.as_array()?,
        "modelId",
        "model",
        Some(&current_value),
    );
    if !choices.iter().any(|c| c.value == current_value) {
        return None;
    }
    Some(ConfigOption {
        id: ConfigId::new("configId", "model").ok()?,
        name: Label::new("configName", "Model").ok()?,
        description: None,
        category: Some(ConfigId::new("configCategory", "model").ok()?),
        default_value: None,
        kind: ConfigKind::Select {
            current_value,
            options: Choices::Flat(BoundedVec::new("modelChoices", choices).ok()?),
        },
    })
}

fn parse_triple(
    entry: &Value,
    id_key: &str,
    field: &'static str,
    seen: &mut HashSet<String>,
) -> Option<(ConfigId, Label, Option<SafeText<16384>>)> {
    let id_str = entry.get(id_key)?.as_str()?;
    if !seen.insert(id_str.to_owned()) {
        return None;
    }
    let id = ConfigId::new(field, id_str).ok()?;
    let raw_name = entry.get("name").and_then(Value::as_str).unwrap_or(id_str);
    let name = bounded_label(field, raw_name).ok()?;
    let description = parse_description(entry.get("description"), field);
    Some((id, name, description))
}

fn parse_description(value: Option<&Value>, field: &'static str) -> Option<SafeText<16384>> {
    let text = normalized_label_text::<512>(field, value?.as_str()?).ok()?;
    SafeText::new(field, text.as_str()).ok()
}

fn bounded_label(field: &'static str, raw: &str) -> Result<Label, String> {
    let clean = normalized_label_text::<MAX_STANDARD_ACP_LABEL_CHARS>(field, raw)
        .map_err(|_| "invalid label".to_owned())?;
    let trimmed = clean.as_str().trim();
    if trimmed.is_empty() {
        return Err("empty label".into());
    }
    Label::new(field, trimmed).map_err(|e| e.to_string())
}
