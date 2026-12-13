use serde_json::Value;

use crate::{
    decode::{MODEL_BYTES, MODEL_ENTRIES, MODEL_NAME_BYTES, bounded_string, opaque_id},
    protocol::{AdapterError, ModelSummary, StateSnapshot},
};

pub(crate) fn parse_models(value: &Value) -> Result<Vec<ModelSummary>, AdapterError> {
    let models = value.get("models").unwrap_or(value);
    let models = models.as_array().ok_or(AdapterError::Malformed)?;
    let mut admitted = Vec::with_capacity(models.len().min(MODEL_ENTRIES));
    let mut total = 0_usize;
    for model in models.iter().take(MODEL_ENTRIES) {
        let parsed = parse_model(model)?;
        let entry_bytes = parsed
            .provider
            .len()
            .saturating_add(parsed.id.len())
            .saturating_add(parsed.name.len());
        if total.saturating_add(entry_bytes) > MODEL_BYTES {
            break;
        }
        total = total.saturating_add(entry_bytes);
        admitted.push(parsed);
    }
    Ok(admitted)
}

pub(super) fn parse_model(model: &Value) -> Result<ModelSummary, AdapterError> {
    let provider = opaque_id(model.get("provider"), 512)?.unwrap_or_default();
    let id = opaque_id(model.get("id").or_else(|| model.get("modelId")), 512)?
        .ok_or(AdapterError::Malformed)?;
    let name = bounded_string(model.get("name"), MODEL_NAME_BYTES)?.unwrap_or_else(|| id.clone());
    let context_window = model
        .get("contextWindow")
        .and_then(Value::as_u64)
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0);
    let reasoning = model
        .get("reasoning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let effort_levels = supported_thinking_levels(reasoning, model.get("thinkingLevelMap"));
    Ok(ModelSummary {
        provider,
        id,
        name,
        context_window,
        reasoning,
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
    const EXTENDED: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
    let map_obj = map.and_then(Value::as_object);
    let levels: Vec<String> = EXTENDED
        .into_iter()
        .filter(|level| {
            let mapped = map_obj.and_then(|m| m.get(*level));
            if matches!(mapped, Some(Value::Null)) {
                return false;
            }
            if matches!(*level, "xhigh" | "max") {
                return mapped.is_some();
            }
            true
        })
        .map(str::to_owned)
        .collect();
    (levels.len() > 1).then_some(levels)
}

pub(crate) fn parse_thinking_levels(value: &Value) -> Result<Vec<String>, AdapterError> {
    let levels = value
        .get("levels")
        .and_then(Value::as_array)
        .ok_or(AdapterError::Malformed)?;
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
            value
                .get("thinkingLevel")
                .or_else(|| value.get("thinking_level")),
            128,
        )?,
        session_id: opaque_id(value.get("sessionId"), 128)?,

        session_file: value
            .get("sessionFile")
            .and_then(Value::as_str)
            .filter(|file| {
                file.len()
                    <= sage_core::limits::LIMITS
                        .wire
                        .absolute_path_bytes_native_only as usize
                    && !file.contains('\0')
            })
            .map(str::to_owned),
        is_streaming: value
            .get("isStreaming")
            .or_else(|| value.get("is_streaming"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        auto_compaction: value.get("autoCompactionEnabled").and_then(Value::as_bool),
    })
}
