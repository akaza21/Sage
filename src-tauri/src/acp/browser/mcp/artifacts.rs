use std::io::BufRead;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::acp::artifacts::{ArtifactCapability, ArtifactToolError};

use super::BrowserMcpError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CallParams {
    pub(super) name: String,
    #[serde(default = "empty_object")]
    pub(super) arguments: Value,
    #[serde(default, rename = "_meta")]
    pub(super) _meta: Option<Value>,
}

pub(super) fn empty_object() -> Value {
    json!({})
}

pub(super) fn call_artifact(
    capability: Option<&dyn ArtifactCapability>,
    params: Value,
) -> Result<Value, BrowserMcpError> {
    let Some(handler) = capability else {
        return Err(BrowserMcpError::InvalidRequest);
    };
    let call: CallParams =
        serde_json::from_value(params).map_err(|_| BrowserMcpError::InvalidRequest)?;
    match handler.call(&call.name, call.arguments) {
        Ok(result) => {
            let text = serde_json::to_string(&result).map_err(|_| BrowserMcpError::Unavailable)?;
            Ok(json!({"content":[{"type":"text","text":text}],"isError":false}))
        }
        Err(ArtifactToolError::InvalidParams(msg)) => {
            Ok(json!({"content":[{"type":"text","text":msg}],"isError":true}))
        }
        Err(ArtifactToolError::Capacity(_)) => Err(BrowserMcpError::Capacity),
        Err(ArtifactToolError::Unavailable(_)) => Err(BrowserMcpError::Unavailable),
    }
}

pub(super) fn valid_tools_list_params(params: &Value) -> bool {
    let Some(object) = params.as_object() else {
        return params.is_null();
    };
    object.iter().all(|(name, value)| match name.as_str() {
        "cursor" => value.is_null(),
        "_meta" => value.is_object(),
        _ => false,
    })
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

pub(in crate::acp::browser) fn read_bounded_line(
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
