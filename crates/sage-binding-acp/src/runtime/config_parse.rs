use std::collections::HashSet;

use serde_json::Value;

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    session_config::{
        Choice, ChoiceGroup, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions,
        ConfirmedModel, Label, Mode, Modes, SessionConfig,
    },
};

use sage_acp_core::{MessageFields, normalized_label_text};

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
    if !options.iter().any(|option| is_kind(option, "model"))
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

pub(super) fn is_kind(option: &ConfigOption, kind: &str) -> bool {
    option.id.as_str() == kind
        || option
            .category
            .as_ref()
            .is_some_and(|category| category.as_str() == kind)
}

pub(super) fn find_option<'a>(options: &'a ConfigOptions, kind: &str) -> Option<&'a ConfigOption> {
    options
        .as_slice()
        .iter()
        .find(|option| is_kind(option, kind))
}

pub(super) fn selection(option: &ConfigOption) -> Option<(&ConfigId, &Choices)> {
    match &option.kind {
        ConfigKind::Select {
            current_value,
            options,
        } => Some((current_value, options)),
        _ => None,
    }
}

pub(super) fn parse_config_options_array(value: &Value) -> Vec<ConfigOption> {
    let mut seen = HashSet::new();
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(parse_config_option)
        .filter(|option| seen.insert(option.id.as_str().to_owned()))
        .take(MAX_STANDARD_ACP_CONFIG_OPTIONS)
        .collect()
}

pub(super) fn derive_confirmed_model(
    options: &ConfigOptions,
    models_value: Option<&Value>,
) -> Option<ConfirmedModel> {
    let (id, name) = match find_option(options, "model").and_then(selection) {
        Some((current, choices)) => {
            let chosen = all_choices(choices).find(|choice| choice.value == *current);
            (current.as_str(), chosen.map(|choice| choice.name.as_str()))
        }
        None => (models_value?.text("currentModelId")?, None),
    };
    Some(ConfirmedModel {
        id: RequiredText::new("confirmedModelId", id).ok()?,
        name: name.and_then(|name| RequiredText::new("confirmedModelName", name).ok()),
    })
}

pub(super) fn derive_confirmed_effort(options: &ConfigOptions) -> Option<RequiredText<512>> {
    let (current, _) = find_option(options, "thought_level").and_then(selection)?;
    RequiredText::new("confirmedEffort", current.as_str()).ok()
}

pub(super) fn extract_available_modes(config: &SessionConfig) -> Vec<String> {
    if let Some(modes) = &config.modes {
        let modes = modes.available_modes.as_slice().iter();
        return modes.map(|mode| mode.id.as_str().to_owned()).collect();
    }
    find_option(&config.config_options, "mode")
        .and_then(selection)
        .into_iter()
        .flat_map(|(_, choices)| all_choices(choices))
        .map(|choice| choice.value.as_str().to_owned())
        .collect()
}

pub(super) fn count_model_choices(config: &SessionConfig) -> usize {
    find_option(&config.config_options, "model")
        .and_then(selection)
        .map_or(0, |(_, choices)| all_choices(choices).count())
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
            let Choice {
                value: id,
                name,
                description,
            } = parse_choice(entry, "id", "mode", &mut seen)?;
            Some(Mode {
                id,
                name,
                description,
            })
        })
        .collect();
    modes.iter().find(|mode| mode.id == current_mode_id)?;
    Some(Modes {
        current_mode_id,
        available_modes: BoundedVec::new("availableModes", modes).ok()?,
    })
}

fn parse_config_option(entry: &Value) -> Option<ConfigOption> {
    let obj = entry.as_object()?;
    let id_str = obj.get("id")?.as_str()?;
    let id = ConfigId::new("configId", id_str).ok()?;
    let name = bounded_label("configName", obj.text("name").unwrap_or(id_str))?;
    let description = parse_description(obj.get("description"), "configDescription");
    let category = obj
        .text("category")
        .and_then(|c| ConfigId::new("configCategory", c).ok());
    let kind = match obj.text("type") {
        Some("select") => {
            let current_value =
                ConfigId::new("currentValue", obj.get("currentValue")?.as_str()?).ok()?;
            let options = parse_choices(obj.get("options")?, &current_value)?;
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

fn parse_choices(value: &Value, preferred: &ConfigId) -> Option<Choices> {
    let array = value.as_array()?;
    if array.first()?.get("group").is_none() {
        return flat_choices(array, "value", "choice", preferred);
    }
    let (mut seen_groups, mut seen_values) = (HashSet::new(), HashSet::new());
    let mut left = MAX_STANDARD_ACP_CHOICES;
    let groups: Vec<ChoiceGroup> = array
        .iter()
        .filter_map(|entry| {
            if left == 0 {
                return None;
            }
            let group = parse_choice(entry, "group", "choiceGroup", &mut seen_groups)?;
            let choices: Vec<Choice> = entry
                .list("options")?
                .iter()
                .filter_map(|entry| parse_choice(entry, "value", "choice", &mut seen_values))
                .take(left)
                .collect();
            left -= choices.len();
            if choices.is_empty() {
                return None;
            }
            Some(ChoiceGroup {
                group: group.value,
                name: group.name,
                options: BoundedVec::new("groupChoices", choices).ok()?,
            })
        })
        .collect();
    if groups.is_empty() {
        return None;
    }
    BoundedVec::new("choices", groups)
        .ok()
        .map(Choices::Grouped)
}

fn flat_choices(
    raw: &[Value],
    id_key: &str,
    field: &'static str,
    preferred: &ConfigId,
) -> Option<Choices> {
    let mut seen = HashSet::new();
    let mut parsed = raw
        .iter()
        .filter_map(|entry| parse_choice(entry, id_key, field, &mut seen));
    let mut choices: Vec<Choice> = parsed.by_ref().take(MAX_STANDARD_ACP_CHOICES).collect();
    let chosen = |choice: &Choice| choice.value == *preferred;
    if !choices.iter().any(chosen)
        && let Some(active) = parsed.find(chosen)
        && let Some(last) = choices.last_mut()
    {
        *last = active;
    }
    if choices.is_empty() {
        return None;
    }
    BoundedVec::new("choices", choices).ok().map(Choices::Flat)
}

fn parse_models_as_option(models: Option<&Value>) -> Option<ConfigOption> {
    let obj = models?.as_object()?;
    let current_value =
        ConfigId::new("currentModelId", obj.get("currentModelId")?.as_str()?).ok()?;
    let options = flat_choices(
        obj.get("availableModels")?.as_array()?,
        "modelId",
        "model",
        &current_value,
    )?;
    if !all_choices(&options).any(|choice| choice.value == current_value) {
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
            options,
        },
    })
}

fn parse_choice(
    entry: &Value,
    id_key: &str,
    field: &'static str,
    seen: &mut HashSet<String>,
) -> Option<Choice> {
    let id_str = entry.get(id_key)?.as_str()?;
    if !seen.insert(id_str.to_owned()) {
        return None;
    }
    Some(Choice {
        value: ConfigId::new(field, id_str).ok()?,
        name: bounded_label(field, entry.text("name").unwrap_or(id_str))?,
        description: parse_description(entry.get("description"), field),
    })
}

fn parse_description(value: Option<&Value>, field: &'static str) -> Option<SafeText<16384>> {
    let text = normalized_label_text::<512>(field, value?.as_str()?).ok()?;
    SafeText::new(field, text.as_str()).ok()
}

fn bounded_label(field: &'static str, raw: &str) -> Option<Label> {
    let clean = normalized_label_text::<MAX_STANDARD_ACP_LABEL_CHARS>(field, raw).ok()?;
    Some(clean.as_str().trim())
        .filter(|label| !label.is_empty())
        .and_then(|label| Label::new(field, label).ok())
}
