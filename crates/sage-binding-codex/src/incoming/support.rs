use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, SafeResourceLocation},
};
use sage_core::limits::LIMITS;

use super::{IngressError, ResourceMapper};
use crate::state::{AdapterError, CodexAdapter};

#[path = "support/sanitize.rs"]
mod sanitize;
pub(crate) use sanitize::{
    command_output_token, sanitize, sanitize_hiding_paths, sanitize_tool_text,
    sanitized_command_line, sanitized_command_line_with_roots, sanitized_command_output,
};

pub(crate) fn is_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
        && !path.contains('\0')
}

pub(crate) fn mapped_path<M: ResourceMapper + ?Sized>(
    path: Option<&str>,
    mapper: &M,
) -> Option<SafeResourceLocation> {
    let path = path.filter(|path| is_path(path))?;
    Some(match mapper.map_existing(path) {
        Ok(resource) => SafeResourceLocation::Resource { resource },
        Err(reason) => SafeResourceLocation::unavailable(reason),
    })
}

pub(crate) fn command_exit_code(item: &Map<String, Value>) -> Option<i32> {
    item.get("exitCode")
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
}

pub(super) fn expect_thread_and_turn<'a>(
    adapter: &CodexAdapter,
    params: &'a Map<String, Value>,
) -> Result<&'a str, IngressError> {
    expect_thread(adapter, params)?;
    let turn = turn_of(params).ok_or(IngressError::Malformed)?;
    adapter.expect_turn(turn)?;
    Ok(turn)
}

pub(super) fn expect_thread<'a>(
    adapter: &CodexAdapter,
    params: &'a Map<String, Value>,
) -> Result<&'a str, IngressError> {
    let thread = text(params, "threadId", 512)?;
    adapter.expect_thread(thread)?;
    Ok(thread)
}

pub(super) fn turn_of(params: &Map<String, Value>) -> Option<&str> {
    params
        .text("turnId")
        .or_else(|| params.get("turn")?.get("id")?.as_str())
}

pub(super) fn parse_usage(params: &Map<String, Value>) -> Option<NormalizedPayload> {
    let usage = params.object("tokenUsage")?;
    let last = usage.object("last")?;
    Some(NormalizedPayload::Usage {
        input_tokens: last.number("inputTokens")?,
        output_tokens: last.number("outputTokens")?,
        context_window: usage
            .number("modelContextWindow")
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0),
    })
}

pub(crate) fn validate_shape(value: &Value) -> Result<(), IngressError> {
    validate_shape_with_catalog(value, sage_acp_core::CommandWirePath::Other)
}

pub(super) fn validate_shape_with_catalog(
    value: &Value,
    path: sage_acp_core::CommandWirePath,
) -> Result<(), IngressError> {
    use sage_acp_core::CommandWirePath;
    let mut nodes = 0_u64;
    fn visit(value: &Value, depth: u64, nodes: &mut u64, path: CommandWirePath) -> bool {
        *nodes = nodes.saturating_add(1);
        if depth > LIMITS.wire.json_depth || *nodes > LIMITS.wire.json_nodes {
            return false;
        }
        match value {
            Value::Array(values) => {
                values.len() <= path.array_limit() as usize
                    && values
                        .iter()
                        .all(|value| visit(value, depth + 1, nodes, path.element()))
            }
            Value::Object(values) => {
                values.len() <= LIMITS.wire.object_members as usize
                    && values.iter().all(|(key, value)| {
                        key.len() <= LIMITS.wire.decoded_key_bytes as usize
                            && visit(value, depth + 1, nodes, path.child(key))
                    })
            }
            _ => true,
        }
    }
    if value.is_array() || !visit(value, 0, &mut nodes, path) {
        Err(IngressError::Malformed)
    } else {
        Ok(())
    }
}

pub(super) fn text<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<&'a str, IngressError> {
    let value = object.text(key).ok_or(IngressError::Malformed)?;
    if value.is_empty() || value.len() > max || value.contains('\0') {
        Err(IngressError::Malformed)
    } else {
        Ok(value)
    }
}

pub(super) fn started_turn_id(
    turn: &Map<String, Value>,
    root_names_turn: impl FnOnce(&str) -> bool,
) -> Result<&str, IngressError> {
    let id = text(turn, "id", 512)?;
    match turn.get("rootTurnId") {
        None | Some(Value::Null) => Ok(id),
        Some(_) => {
            let root = text(turn, "rootTurnId", 512)?;
            Ok(if root_names_turn(root) { root } else { id })
        }
    }
}

pub(super) fn safe_text(
    value: Option<&Value>,
    max: usize,
    field: &'static str,
) -> Result<SafeText<262144>, IngressError> {
    let value = value
        .and_then(Value::as_str)
        .ok_or(IngressError::Malformed)?;
    if value.len() > max {
        return Err(IngressError::Content);
    }
    Ok(SafeText::new(field, sanitize(value))?)
}

pub(super) fn error_payload(
    code: &str,
    message: &str,
    retryable: bool,
) -> Result<NormalizedPayload, IngressError> {
    if message.len() > LIMITS.wire.error_bytes as usize {
        return Err(IngressError::Content);
    }
    Ok(NormalizedPayload::Error {
        kind: None,
        code: SafeText::new("errorCode", code)?,
        message: SafeText::new("errorMessage", sanitize(message))?,
        retryable,
        reason: None,
    })
}

pub(crate) fn is_browse_alias(label: &str) -> bool {
    matches!(
        label,
        sage_acp_core::CURATED_BROWSE_TOOL_NAME | "sage.browse"
    )
}

pub(super) fn unsupported(kind: &str, summary: &str) -> Result<NormalizedPayload, IngressError> {
    Ok(NormalizedPayload::Unsupported {
        external_kind: SafeText::new("externalKind", sanitize(kind))?,
        summary: SafeText::new("unsupportedSummary", summary)?,
    })
}

pub(super) fn request_id_text(value: &Value) -> Result<String, IngressError> {
    let (kind, value) = match value {
        Value::String(value) => ("string", value.clone()),
        Value::Number(value) => ("number", value.to_string()),
        _ => return Err(IngressError::Malformed),
    };
    if value.is_empty() {
        return Err(IngressError::Malformed);
    }
    let value = format!("{kind}:{value}");
    (value.len() <= 512)
        .then_some(value)
        .ok_or(IngressError::Malformed)
}

pub(super) fn capability(_: AdapterError) -> IngressError {
    IngressError::CapabilityUnavailable
}

pub(super) fn permission(_: AdapterError) -> IngressError {
    IngressError::PermissionTeardownRequired
}
