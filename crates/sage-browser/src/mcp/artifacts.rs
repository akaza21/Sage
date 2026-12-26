use std::io::BufRead;

use serde_json::{Value, json};

use sage_acp_core::{ArtifactCapability, ArtifactToolError, JsonRpcEnvelope};
use sage_core::limits::BROWSER_LIMITS;

use super::BrowserMcpError;

pub(super) enum CallFailure {
    Protocol(BrowserMcpError),
    InvalidParams(String),
}

impl From<BrowserMcpError> for CallFailure {
    fn from(error: BrowserMcpError) -> Self {
        Self::Protocol(error)
    }
}

pub(super) fn mcp_tool_ok(value: &Value) -> Result<Value, BrowserMcpError> {
    let text = serde_json::to_string(value).map_err(|_| BrowserMcpError::Unavailable)?;
    let mut out = json!({"content":[{"type":"text","text":text}],"isError":false});
    if value.is_object()
        && text.len().saturating_mul(2).saturating_add(512) <= BROWSER_LIMITS.result_bytes
    {
        out["structuredContent"] = value.clone();
    }
    Ok(out)
}

pub(super) fn tool_error(text: &str) -> Value {
    json!({"content":[{"type":"text","text":text}],"isError":true})
}

pub(super) fn call_artifact(
    capability: Option<&dyn ArtifactCapability>,
    params: Value,
) -> Result<Value, CallFailure> {
    let Some(handler) = capability else {
        return Err(BrowserMcpError::InvalidRequest.into());
    };
    let (name, arguments) = JsonRpcEnvelope::parse_tool_call_params(params)
        .map_err(|err| CallFailure::InvalidParams(err.to_string()))?;
    match handler.call(&name, arguments) {
        Ok(result) => mcp_tool_ok(&result).map_err(Into::into),
        Err(ArtifactToolError::InvalidParams(message)) => Ok(tool_error(&message)),
        Err(ArtifactToolError::Capacity(_)) => Err(BrowserMcpError::Capacity.into()),
        Err(ArtifactToolError::Unavailable(_)) => Err(BrowserMcpError::Unavailable.into()),
    }
}

pub(super) fn valid_tools_list_params(params: &Value) -> bool {
    let Some(object) = params.as_object() else {
        return params.is_null();
    };
    let cursor_ok = object.get("cursor").is_none_or(Value::is_null);
    let meta_ok = object
        .get("_meta")
        .is_none_or(|v| v.is_null() || v.is_object());
    cursor_ok && meta_ok
}

pub(super) fn json_rpc_error(
    id: &Value,
    code: i32,
    message: &str,
) -> Result<Vec<u8>, BrowserMcpError> {
    serde_json::to_vec(&json!({
        "jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}
    }))
    .map_err(|_| BrowserMcpError::Unavailable)
}

pub(crate) fn read_bounded_line(
    reader: &mut impl BufRead,
    frame: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, BrowserMcpError> {
    loop {
        let buffer = reader
            .fill_buf()
            .map_err(|_| BrowserMcpError::Unavailable)?;
        if buffer.is_empty() {
            return Ok(!frame.is_empty());
        }
        let take = buffer
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(buffer.len(), |index| index + 1);
        if frame.len().saturating_add(take) > limit {
            return Err(BrowserMcpError::Capacity);
        }
        let done = buffer[take - 1] == b'\n';
        frame.extend_from_slice(&buffer[..take]);
        reader.consume(take);
        if done {
            return Ok(true);
        }
    }
}
