use sage_core::error::AppError;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::MessageFields;

const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_MCP_PROTOCOL_VERSIONS: [&str; 4] =
    ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Deserialize)]
pub struct JsonRpcEnvelope {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Deserialize)]
struct McpCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

impl JsonRpcEnvelope {
    pub fn is_notification(value: &Value) -> bool {
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return false;
        };
        value["jsonrpc"] == "2.0"
            && (value.get("id").is_none()
                || (value.get("id") == Some(&Value::Null) && method.starts_with("notifications/")))
    }

    pub fn negotiated_protocol_version(&self) -> &'static str {
        let requested = self.params.text("protocolVersion");
        SUPPORTED_MCP_PROTOCOL_VERSIONS
            .into_iter()
            .find(|supported| Some(*supported) == requested)
            .unwrap_or(DEFAULT_MCP_PROTOCOL_VERSION)
    }

    pub fn parse_tool_call_params(params: Value) -> Result<(String, Value), AppError> {
        let invalid = |detail: String| {
            AppError::InvalidRequest(format!("Invalid tool call parameters: {detail}"))
        };
        let call: McpCallParams =
            serde_json::from_value(params).map_err(|err| invalid(err.to_string()))?;
        if call.name.trim().is_empty() {
            return Err(invalid("'name' must not be empty".into()));
        }
        let arguments = match call.arguments {
            Value::Null => Value::Object(Map::new()),
            Value::Object(_) => call.arguments,
            _ => return Err(invalid("'arguments' must be a JSON object".into())),
        };
        Ok((call.name, arguments))
    }
}
