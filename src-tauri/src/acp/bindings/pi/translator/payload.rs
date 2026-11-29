use serde_json::Value;

use crate::acp::bindings::pi::{
    decode::{
        EXTERNAL_ID_BYTES, MODEL_BYTES, MODEL_ENTRIES, MODEL_NAME_BYTES, bounded_string, opaque_id,
        validate_opaque_text,
    },
    protocol::{AdapterError, ModelSummary, StateSnapshot},
};

pub(in crate::acp::bindings::pi) fn parse_models(
    value: &Value,
) -> Result<Vec<ModelSummary>, AdapterError> {
    let models = value.get("models").unwrap_or(value);
    let models = models.as_array().ok_or(AdapterError::Malformed)?;
    if models.len() > MODEL_ENTRIES {
        return Err(AdapterError::Limit("model count"));
    }
    preflight_models(models)?;
    models.iter().map(parse_model).collect()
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
    Ok(ModelSummary {
        provider,
        id,
        name,
        context_window,
    })
}

pub(super) fn parse_thinking_levels(value: &Value) -> Result<Vec<String>, AdapterError> {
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

pub(in crate::acp::bindings::pi) fn parse_state(
    value: &Value,
) -> Result<StateSnapshot, AdapterError> {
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
        // A local path Sage hands back to Pi to reopen the chat; never shown.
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

fn preflight_models(models: &[Value]) -> Result<(), AdapterError> {
    let mut total = 0_usize;
    for model in models {
        let provider = optional_opaque(model.get("provider"))?;
        let id = required_opaque(model.get("id").or_else(|| model.get("modelId")))?;
        let name = model
            .get("name")
            .map(|value| required_text(Some(value)))
            .transpose()?
            .unwrap_or(id);
        if name.len() > MODEL_NAME_BYTES {
            return Err(AdapterError::Limit("text bytes"));
        }
        total = total
            .checked_add(provider.len())
            .and_then(|value| value.checked_add(id.len()))
            .and_then(|value| value.checked_add(name.len()))
            .ok_or(AdapterError::Limit("model bytes"))?;
        if total > MODEL_BYTES {
            return Err(AdapterError::Limit("model bytes"));
        }
    }
    Ok(())
}

fn optional_opaque(value: Option<&Value>) -> Result<&str, AdapterError> {
    let Some(value) = value else { return Ok("") };
    let text = required_text(Some(value))?;
    validate_opaque_text(text, EXTERNAL_ID_BYTES)?;
    Ok(text)
}

fn required_opaque(value: Option<&Value>) -> Result<&str, AdapterError> {
    let text = required_text(value)?;
    validate_opaque_text(text, EXTERNAL_ID_BYTES)?;
    Ok(text)
}

fn required_text(value: Option<&Value>) -> Result<&str, AdapterError> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(AdapterError::Malformed)?;
    if text.contains('\0') {
        return Err(AdapterError::Limit("text bytes"));
    }
    Ok(text)
}
