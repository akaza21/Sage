use sage_core::error::AppError;
use serde::Deserialize;
use serde_json::{Value, json};

const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_MCP_PROTOCOL_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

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
        let Some(requested) = self.params.get("protocolVersion").and_then(Value::as_str) else {
            return DEFAULT_MCP_PROTOCOL_VERSION;
        };
        SUPPORTED_MCP_PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|supported| *supported == requested)
            .unwrap_or(DEFAULT_MCP_PROTOCOL_VERSION)
    }

    pub fn parse_tool_call_params(params: Value) -> Result<(String, Value), AppError> {
        let call: McpCallParams = serde_json::from_value(params).map_err(|err| {
            AppError::InvalidRequest(format!("Invalid tool call parameters: {err}"))
        })?;
        if call.name.trim().is_empty() {
            return Err(AppError::InvalidRequest(
                "Invalid tool call parameters: 'name' must not be empty".into(),
            ));
        }
        let arguments = if call.arguments.is_null() {
            json!({})
        } else if call.arguments.is_object() {
            call.arguments
        } else {
            return Err(AppError::InvalidRequest(
                "Invalid tool call parameters: 'arguments' must be a JSON object".into(),
            ));
        };
        Ok((call.name, arguments))
    }
}
