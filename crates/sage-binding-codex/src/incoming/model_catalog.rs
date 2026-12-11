use super::{
    IngressError, ModelDescriptor, ReasoningEffort,
    support::{content, text},
};
use sage_acp_protocol::contract::RequiredText;
use sage_core::limits::LIMITS;
use serde_json::{Map, Value};

pub(super) fn parse_models(
    result: &Map<String, Value>,
) -> Result<(Vec<ModelDescriptor>, Option<RequiredText<512>>), IngressError> {
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or(IngressError::Malformed)?;
    let max_entries = LIMITS.wire.models_or_config_entries as usize;
    let mut total = 0_usize;
    let mut models = Vec::with_capacity(data.len().min(max_entries));
    for value in data {
        if models.len() >= max_entries {
            break;
        }
        let Some(model) = value.as_object() else {
            continue;
        };
        let Ok(id) = text(model, "id", 512) else {
            continue;
        };
        if models
            .iter()
            .any(|existing: &ModelDescriptor| existing.id.as_str() == id)
        {
            continue;
        }
        let Ok(name) = text(model, "displayName", 512) else {
            continue;
        };
        let default_effort = model
            .get("defaultReasoningEffort")
            .and_then(Value::as_str)
            .and_then(|value| {
                RequiredText::<512>::new("defaultReasoningEffort", value.to_owned()).ok()
            });
        let supported_efforts = model
            .get("supportedReasoningEfforts")
            .map(parse_reasoning_efforts)
            .transpose()?
            .unwrap_or_default();
        let mut next_total = total
            .saturating_add(id.len())
            .saturating_add(name.len())
            .saturating_add(
                default_effort
                    .as_ref()
                    .map_or(0, |value| value.as_str().len()),
            );
        for effort in &supported_efforts {
            next_total = next_total
                .saturating_add(effort.id.as_str().len())
                .saturating_add(effort.description.len());
        }
        if next_total > LIMITS.wire.models_or_config_bytes as usize {
            break;
        }
        total = next_total;
        models.push(ModelDescriptor {
            id: RequiredText::new("modelId", id.to_owned()).map_err(content)?,
            name: RequiredText::new("modelName", name.to_owned()).map_err(content)?,
            is_default: model
                .get("isDefault")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            supported_efforts,
            default_effort,
        });
    }
    let next_cursor = result
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(|cursor| {
            if cursor.is_empty() || cursor.len() > LIMITS.wire.page_cursor_bytes as usize {
                return Err(IngressError::CollectionLimit);
            }
            RequiredText::new("modelCursor", cursor.to_owned()).map_err(content)
        })
        .transpose()?;
    Ok((models, next_cursor))
}

pub(crate) fn parse_reasoning_efforts(value: &Value) -> Result<Vec<ReasoningEffort>, IngressError> {
    let values = value.as_array().ok_or(IngressError::Malformed)?;
    if values.len() > LIMITS.codex.reasoning_efforts_per_model as usize {
        return Err(IngressError::CollectionLimit);
    }
    let mut efforts = Vec::with_capacity(values.len());
    for value in values {
        let Some(effort) = value.as_object() else {
            continue;
        };
        let description = match effort.get("description") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(description)) if description.contains('\0') => {
                return Err(IngressError::Malformed);
            }
            Some(Value::String(description)) if description.len() <= 8_192 => description.clone(),
            Some(_) => String::new(),
        };
        efforts.push(ReasoningEffort {
            id: RequiredText::new(
                "reasoningEffort",
                text(effort, "reasoningEffort", 512)?.to_owned(),
            )
            .map_err(content)?,
            description,
        });
    }
    Ok(efforts)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::parse_reasoning_efforts;

    #[test]
    fn an_effort_with_new_members_or_no_description_is_still_offered() {
        let efforts = parse_reasoning_efforts(&json!([
            {"reasoningEffort":"high","description":"Deep","budget":"large"},
            {"reasoningEffort":"ultra"},
            {"reasoningEffort":"low","description":null}
        ]))
        .unwrap();
        let read = efforts
            .iter()
            .map(|effort| (effort.id.as_str(), effort.description.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(read, [("high", "Deep"), ("ultra", ""), ("low", "")]);
    }
}
