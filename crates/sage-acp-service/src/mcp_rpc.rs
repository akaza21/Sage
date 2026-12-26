use sage_acp_core::JsonRpcEnvelope;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

pub(crate) fn decode_tool<Args: DeserializeOwned, Answer: Serialize, Refusal>(
    args: Value,
    invalid: impl Fn(String) -> Refusal,
    run: impl FnOnce(Args) -> Result<Answer, Refusal>,
) -> Result<Value, Refusal> {
    let args = serde_json::from_value(args)
        .map_err(|error| invalid(format!("Invalid arguments: {error}")))?;
    serde_json::to_value(run(args)?).map_err(|error| invalid(error.to_string()))
}

/// What one of Sage's local tool servers tells an agent about itself.
pub(crate) struct McpServerInfo {
    pub(crate) name: &'static str,
    pub(crate) version: &'static str,
    pub(crate) instructions: String,
    pub(crate) tools: fn() -> Vec<Value>,
}

impl McpServerInfo {
    pub(crate) fn answer(
        self,
        frame: &[u8],
        max_bytes: usize,
        call_tool: impl FnOnce(Value) -> Value,
    ) -> Option<Vec<u8>> {
        if frame.len() > max_bytes {
            return Some(rpc_error(&Value::Null, -32600, "Frame exceeds limit"));
        }
        let value: Value = match serde_json::from_slice(frame) {
            Ok(value) => value,
            Err(_) => return Some(rpc_error(&Value::Null, -32700, "Invalid JSON")),
        };
        if JsonRpcEnvelope::is_notification(&value) {
            return None;
        }
        let envelope: JsonRpcEnvelope = match serde_json::from_value(value) {
            Ok(envelope) => envelope,
            Err(_) => return Some(rpc_error(&Value::Null, -32600, "Invalid request")),
        };
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Some(rpc_error(&Value::Null, -32600, "Invalid JSON-RPC envelope"));
        }
        let result = match envelope.method.as_str() {
            "initialize" => json!({
                "protocolVersion": envelope.negotiated_protocol_version(),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": self.name, "version": self.version },
                "instructions": self.instructions
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": (self.tools)() }),
            "tools/call" => call_tool(envelope.params),
            "resources/list" => json!({ "resources": [] }),
            "prompts/list" => json!({ "prompts": [] }),
            _ => return Some(rpc_error(&envelope.id, -32601, "Method not found")),
        };
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": envelope.id, "result": result})).ok()
    }
}

pub(crate) fn rpc_error(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .unwrap_or_default()
}
