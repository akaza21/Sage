//! Cross-platform `sage-agents` JSON-RPC 2.0 MCP server (7 compact tools
//! totaling <= 4.5 KiB) plus loopback authenticated TCP host and stdio bridge.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) use super::mcp_transport::AgentsMcpTcpHost;
pub use super::mcp_transport::run_agents_mcp_bridge_if_requested;
use super::{DelegatedSubthreadRead, DelegatedSubthreadSummary};
use sage_acp_core::host_tools::AGENTS_MCP_SERVER_NAME;

const MAX_FRAME_BYTES: usize = 131_072;
const SERVER_INSTRUCTIONS: &str = "Sage cross-harness agent delegation. Use sage_list_harnesses to inspect installed harnesses, sage_spawn_subthread to start an interactive child sub-thread on any admitted harness, sage_message_subthread for follow-ups, sage_list_subthreads and sage_read_subthread to inspect results, sage_wait_subthread (1-30s) to wait cleanly, and sage_cancel_subthread to stop a child.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessListing {
    pub binding_id: String,
    pub name: String,
    pub default_model_id: Option<String>,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SpawnArgs {
    pub title: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub harness_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub access_mode: Option<String>,
    #[serde(default)]
    pub workspace_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MessageArgs {
    pub subthread_id: String,
    pub prompt: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SubthreadIdArgs {
    pub subthread_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WaitArgs {
    #[serde(default)]
    pub subthread_ids: Option<Vec<String>>,
    #[serde(default)]
    pub wait_for: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

pub(crate) trait AgentsOrchestrationPort: Send + Sync + 'static {
    fn list_harnesses(&self) -> Result<Vec<HarnessListing>, String>;
    fn spawn_subthread(&self, args: SpawnArgs) -> Result<DelegatedSubthreadSummary, String>;
    fn message_subthread(&self, args: MessageArgs) -> Result<DelegatedSubthreadSummary, String>;
    fn list_subthreads(&self) -> Result<Vec<DelegatedSubthreadSummary>, String>;
    fn read_subthread(&self, subthread_id: &str) -> Result<DelegatedSubthreadRead, String>;
    fn wait_subthread(&self, args: WaitArgs) -> Result<Vec<DelegatedSubthreadSummary>, String>;
    fn cancel_subthread(&self, subthread_id: &str) -> Result<DelegatedSubthreadSummary, String>;
}

pub(crate) fn agents_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_list_harnesses",
            "description": "List installed Sage harnesses and their models.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "sage_spawn_subthread",
            "description": "Spawn a durable child sub-thread on any admitted harness.",
            "inputSchema": {
                "type": "object",
                "required": ["title", "prompt"],
                "additionalProperties": false,
                "properties": {
                    "title": {"type": "string"},
                    "role": {"type": "string"},
                    "harnessId": {"type": "string"},
                    "modelId": {"type": "string"},
                    "effort": {"type": "string"},
                    "prompt": {"type": "string"},
                    "accessMode": {"type": "string", "enum": ["readOnly","plan","ask","acceptEdits","workspaceWrite","auto","fullAccess"]},
                    "workspaceMode": {"type": "string", "enum": ["readOnly","shared","worktree"]}
                }
            }
        }),
        json!({
            "name": "sage_message_subthread",
            "description": "Send a follow-up prompt to an owned child sub-thread.",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId", "prompt"],
                "additionalProperties": false,
                "properties": {
                    "subthreadId": {"type": "string"},
                    "prompt": {"type": "string"}
                }
            }
        }),
        json!({
            "name": "sage_list_subthreads",
            "description": "List child sub-threads of this chat with live status.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "sage_read_subthread",
            "description": "Read bounded summary, latest answer, files, and artifacts of a child sub-thread.",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId"],
                "additionalProperties": false,
                "properties": {"subthreadId": {"type": "string"}}
            }
        }),
        json!({
            "name": "sage_wait_subthread",
            "description": "Wait 1-30s until child sub-threads finish or need user attention.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "subthreadIds": {"type": "array", "items": {"type": "string"}},
                    "waitFor": {"type": "string", "enum": ["any", "all"]},
                    "timeoutSecs": {"type": "integer", "minimum": 1, "maximum": 30}
                }
            }
        }),
        json!({
            "name": "sage_cancel_subthread",
            "description": "Cancel an active child sub-thread turn.",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId"],
                "additionalProperties": false,
                "properties": {"subthreadId": {"type": "string"}}
            }
        }),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    jsonrpc: String,
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

pub(crate) struct AgentsMcpServer<P: AgentsOrchestrationPort> {
    port: Arc<P>,
}

impl<P: AgentsOrchestrationPort> AgentsMcpServer<P> {
    pub(crate) fn new(port: Arc<P>) -> Self {
        Self { port }
    }

    pub(crate) fn handle(&self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame.len() > MAX_FRAME_BYTES {
            return Some(rpc_error(&Value::Null, -32600, "Frame exceeds limit"));
        }
        let value: Value = match serde_json::from_slice(frame) {
            Ok(v) => v,
            Err(_) => return Some(rpc_error(&Value::Null, -32700, "Invalid JSON")),
        };
        if value["jsonrpc"] == "2.0"
            && value.get("id").is_none()
            && value.get("method").and_then(Value::as_str).is_some()
        {
            return None;
        }
        let envelope: Envelope = match serde_json::from_value(value) {
            Ok(e) => e,
            Err(_) => return Some(rpc_error(&Value::Null, -32600, "Invalid request")),
        };
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Some(rpc_error(&Value::Null, -32600, "Invalid JSON-RPC envelope"));
        }
        let result = match envelope.method.as_str() {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": AGENTS_MCP_SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                "instructions": SERVER_INSTRUCTIONS
            }),
            "tools/list" => json!({ "tools": agents_mcp_tools() }),
            "tools/call" => self.handle_tool_call(envelope.params),
            _ => return Some(rpc_error(&envelope.id, -32601, "Method not found")),
        };
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": envelope.id, "result": result})).ok()
    }

    fn handle_tool_call(&self, params: Value) -> Value {
        let Ok(call) = serde_json::from_value::<CallParams>(params) else {
            return tool_error("Invalid tool call parameters");
        };
        let args = if call.arguments.is_null() {
            json!({})
        } else {
            call.arguments
        };
        let outcome: Result<Value, String> = match call.name.as_str() {
            "sage_list_harnesses" => self
                .port
                .list_harnesses()
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_spawn_subthread" => serde_json::from_value::<SpawnArgs>(args)
                .map_err(|e| format!("Invalid arguments: {e}"))
                .and_then(|a| self.port.spawn_subthread(a))
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_message_subthread" => serde_json::from_value::<MessageArgs>(args)
                .map_err(|e| format!("Invalid arguments: {e}"))
                .and_then(|a| self.port.message_subthread(a))
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_list_subthreads" => self
                .port
                .list_subthreads()
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_read_subthread" => serde_json::from_value::<SubthreadIdArgs>(args)
                .map_err(|e| format!("Invalid arguments: {e}"))
                .and_then(|a| self.port.read_subthread(&a.subthread_id))
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_wait_subthread" => serde_json::from_value::<WaitArgs>(args)
                .map_err(|e| format!("Invalid arguments: {e}"))
                .and_then(|a| self.port.wait_subthread(a))
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            "sage_cancel_subthread" => serde_json::from_value::<SubthreadIdArgs>(args)
                .map_err(|e| format!("Invalid arguments: {e}"))
                .and_then(|a| self.port.cancel_subthread(&a.subthread_id))
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            _ => Err(format!("Unknown tool: {}", call.name)),
        };
        match outcome {
            Ok(data) => json!({
                "content": [{"type": "text", "text": serde_json::to_string(&data).unwrap_or_default()}],
                "structuredContent": data,
                "isError": false
            }),
            Err(message) => tool_error(&message),
        }
    }
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true
    })
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    }))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_mcp_tool_schema_stays_within_eager_budget() {
        let serialized = serde_json::to_string(&agents_mcp_tools()).unwrap();
        assert!(
            serialized.len() <= 4_500,
            "sage-agents schema is {} bytes (> 4500)",
            serialized.len()
        );
    }
}
