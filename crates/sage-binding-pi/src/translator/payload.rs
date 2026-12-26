use sage_acp_core::MessageFields;
use serde_json::Value;

use super::THINKING_LEVELS;
use crate::{
    decode::{
        MODEL_BYTES, MODEL_ENTRIES, MODEL_NAME_BYTES, bounded_string, first_field, opaque_id,
    },
    protocol::{AdapterError, ModelSummary, StateSnapshot},
};

pub(crate) fn parse_models(value: &Value) -> Result<Vec<ModelSummary>, AdapterError> {
    let models = value.get("models").unwrap_or(value);
    let models = models.as_array().ok_or(AdapterError::Malformed)?;
    let mut admitted = Vec::with_capacity(models.len().min(MODEL_ENTRIES));
    let mut total = 0_usize;
    for model in models.iter().take(MODEL_ENTRIES) {
        let parsed = parse_model(model)?;
        let entry_bytes = parsed.provider.len() + parsed.id.len() + parsed.name.len();
        total += entry_bytes;
        if total > MODEL_BYTES {
            break;
        }
        admitted.push(parsed);
    }
    Ok(admitted)
}

pub(super) fn parse_model(model: &Value) -> Result<ModelSummary, AdapterError> {
    let provider = opaque_id(model.get("provider"), 512)?.unwrap_or_default();
    let id =
        opaque_id(first_field(model, &["id", "modelId"]), 512)?.ok_or(AdapterError::Malformed)?;
    let name = bounded_string(model.get("name"), MODEL_NAME_BYTES)?.unwrap_or_else(|| id.clone());
    let context_window = model
        .number("contextWindow")
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0);
    let reasoning = model.flag("reasoning").unwrap_or(false);
    let effort_levels = supported_thinking_levels(reasoning, model.get("thinkingLevelMap"));
    Ok(ModelSummary {
        provider,
        id,
        name,
        context_window,
        effort_levels,
    })
}

/// Computes supported thinking levels matching Pi's `getSupportedThinkingLevels(model)`:
/// - non-reasoning models offer no effort selector (`None`);
/// - reasoning models support `off`, `minimal`, `low`, `medium`, `high` unless explicitly
///   mapped to `null` in `thinkingLevelMap`, and support `xhigh`/`max` only when explicitly
///   mapped to a non-null entry in `thinkingLevelMap`.
fn supported_thinking_levels(reasoning: bool, map: Option<&Value>) -> Option<Vec<String>> {
    if !reasoning {
        return None;
    }
    let levels: Vec<String> = THINKING_LEVELS
        .into_iter()
        .filter(|level| match map.and_then(|map| map.get(*level)) {
            Some(mapped) => !mapped.is_null(),
            None => !matches!(*level, "xhigh" | "max"),
        })
        .map(str::to_owned)
        .collect();
    (levels.len() > 1).then_some(levels)
}

pub(crate) fn parse_thinking_levels(value: &Value) -> Result<Vec<String>, AdapterError> {
    let levels = value.list("levels").ok_or(AdapterError::Malformed)?;
    if levels.len() > 7 {
        return Err(AdapterError::Limit("thinking levels"));
    }
    let mut output = Vec::new();
    for level in levels {
        let level = level.as_str().ok_or(AdapterError::Malformed)?;
        if !super::valid_thinking_level(level) || output.iter().any(|other| other == level) {
            return Err(AdapterError::Malformed);
        }
        output.push(level.to_owned());
    }
    Ok(output)
}

pub(crate) fn parse_state(value: &Value) -> Result<StateSnapshot, AdapterError> {
    let model = value
        .get("model")
        .filter(|model| model.is_object())
        .map(parse_model)
        .transpose()?;
    Ok(StateSnapshot {
        model,
        thinking_level: bounded_string(
            first_field(value, &["thinkingLevel", "thinking_level"]),
            128,
        )?,
        session_id: opaque_id(value.get("sessionId"), 128)?,

        session_file: value
            .text("sessionFile")
            .filter(|file| {
                file.len()
                    <= sage_core::limits::LIMITS
                        .wire
                        .absolute_path_bytes_native_only as usize
                    && !file.contains('\0')
            })
            .map(str::to_owned),
        auto_compaction: value.flag("autoCompactionEnabled"),
    })
}
