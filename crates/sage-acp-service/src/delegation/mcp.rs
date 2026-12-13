use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use crate::error::DelegationPortError;
use sage_acp_core::AGENTS_MCP_SERVER_NAME;
use sage_workbench_store::{DelegatedSubthreadRead, DelegatedSubthreadSummary};

const MAX_FRAME_BYTES: usize = 131_072;
const SERVER_INSTRUCTIONS: &str = "Sage cross-harness agent delegation. Use sage_list_harnesses to inspect installed harnesses, sage_spawn_subthread to start an interactive child sub-thread on any admitted harness, sage_message_subthread for follow-ups, sage_list_subthreads and sage_read_subthread to inspect results, sage_wait_subthread (1-30s) to wait cleanly, and sage_cancel_subthread to stop a child.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessListing {
    pub binding_id: String,
    pub name: String,
    pub default_model_id: Option<String>,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpawnArgs {
    pub title: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, alias = "harness_id")]
    pub harness_id: Option<String>,
    #[serde(default, alias = "model_id")]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub prompt: String,
    #[serde(default, alias = "access_mode")]
    pub access_mode: Option<String>,
    #[serde(default, alias = "workspace_mode")]
    pub workspace_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageArgs {
    #[serde(alias = "subthread_id")]
    pub subthread_id: String,
    pub prompt: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SubthreadIdArgs {
    #[serde(alias = "subthread_id")]
    pub subthread_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitArgs {
    #[serde(default, alias = "subthread_ids")]
    pub subthread_ids: Option<Vec<String>>,
    #[serde(default, alias = "wait_for")]
    pub wait_for: Option<String>,
    #[serde(default, alias = "timeout_secs")]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyAgentsArgs {}

pub trait AgentsOrchestrationPort: Send + Sync + 'static {
    fn list_harnesses(&self) -> Result<Vec<HarnessListing>, DelegationPortError>;
    fn spawn_subthread(
        &self,
        args: SpawnArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError>;
    fn message_subthread(
        &self,
        args: MessageArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError>;
    fn list_subthreads(&self) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError>;
    fn read_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadRead, DelegationPortError>;
    fn wait_subthread(
        &self,
        args: WaitArgs,
    ) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError>;
    fn cancel_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError>;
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

use sage_acp_core::JsonRpcEnvelope;

pub struct AgentsMcpServer<P: AgentsOrchestrationPort> {
    port: Arc<P>,
}

impl<P: AgentsOrchestrationPort> AgentsMcpServer<P> {
    pub fn new(port: Arc<P>) -> Self {
        Self { port }
    }

    pub fn handle(&self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame.len() > MAX_FRAME_BYTES {
            return Some(rpc_error(&Value::Null, -32600, "Frame exceeds limit"));
        }
        let value: Value = match serde_json::from_slice(frame) {
            Ok(v) => v,
            Err(_) => return Some(rpc_error(&Value::Null, -32700, "Invalid JSON")),
        };
        if JsonRpcEnvelope::is_notification(&value) {
            return None;
        }
        let envelope: JsonRpcEnvelope = match serde_json::from_value(value) {
            Ok(e) => e,
            Err(_) => return Some(rpc_error(&Value::Null, -32600, "Invalid request")),
        };
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Some(rpc_error(&Value::Null, -32600, "Invalid JSON-RPC envelope"));
        }
        let result = match envelope.method.as_str() {
            "initialize" => json!({
                "protocolVersion": envelope.negotiated_protocol_version(),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": AGENTS_MCP_SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                "instructions": SERVER_INSTRUCTIONS
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": agents_mcp_tools() }),
            "tools/call" => self.handle_tool_call(envelope.params),
            "resources/list" => json!({ "resources": [] }),
            "prompts/list" => json!({ "prompts": [] }),
            _ => return Some(rpc_error(&envelope.id, -32601, "Method not found")),
        };
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": envelope.id, "result": result})).ok()
    }

    fn handle_tool_call(&self, params: Value) -> Value {
        let (name, args) = match JsonRpcEnvelope::parse_tool_call_params(params) {
            Ok(parsed) => parsed,
            Err(err) => return tool_error(&err.to_string()),
        };
        let outcome: Result<Value, String> = match name.as_str() {
            "sage_list_harnesses" => decode_tool(args, |_: EmptyAgentsArgs| {
                self.port
                    .list_harnesses()
                    .map(|harnesses| json!({ "harnesses": harnesses }))
            }),
            "sage_spawn_subthread" => decode_tool(args, |a| self.port.spawn_subthread(a)),
            "sage_message_subthread" => decode_tool(args, |a| self.port.message_subthread(a)),
            "sage_list_subthreads" => decode_tool(args, |_: EmptyAgentsArgs| {
                self.port
                    .list_subthreads()
                    .map(|subthreads| json!({ "subthreads": subthreads }))
            }),
            "sage_read_subthread" => decode_tool(args, |a: SubthreadIdArgs| {
                self.port.read_subthread(&a.subthread_id)
            }),
            "sage_wait_subthread" => decode_tool(args, |a| {
                self.port
                    .wait_subthread(a)
                    .map(|subthreads| json!({ "subthreads": subthreads }))
            }),
            "sage_cancel_subthread" => decode_tool(args, |a: SubthreadIdArgs| {
                self.port.cancel_subthread(&a.subthread_id)
            }),
            _ => Err(format!("Unknown tool: {name}")),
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

fn encode_tool<T: Serialize>(result: Result<T, DelegationPortError>) -> Result<Value, String> {
    result
        .map_err(|e| e.to_string())
        .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

fn decode_tool<A: for<'de> Deserialize<'de>, T: Serialize>(
    args: Value,
    run: impl FnOnce(A) -> Result<T, DelegationPortError>,
) -> Result<Value, String> {
    let parsed =
        serde_json::from_value::<A>(args).map_err(|e| format!("Invalid arguments: {e}"))?;
    encode_tool(run(parsed))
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
