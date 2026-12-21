use std::sync::Arc;

use sage_acp_core::{AGENTS_MCP_SERVER_NAME, JsonRpcEnvelope};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::schema::agents_mcp_tools;
use super::supervisor_wait::WaitCancelToken;
use super::wire::{
    AGENTS_PROTOCOL_VERSION, CancelArgs, CancelResult, CapabilitiesResult, DelegationError,
    DelegationErrorCode, EmptyArgs, ListSubthreadsArgs, ListSubthreadsResult, MessageArgs,
    MessageResult, ReadArgs, ReadResult, SpawnArgs, SpawnResult, WaitArgs, WaitResult,
    wrap_error_envelope, wrap_success_envelope,
};

const MAX_FRAME_BYTES: usize = 131_072;
pub const SERVER_INSTRUCTIONS: &str = "Completion wakes this chat. Do not poll. Use sage_list_harnesses to inspect capabilities, sage_spawn_subthread to start a child sub-agent, sage_read_subthread to inspect results, sage_message_subthread for follow-ups, sage_cancel_subthread to stop a child, sage_list_subthreads to list children, and sage_wait_subthread only when the current turn needs the result synchronously.";

pub trait AgentsOrchestrationPort: Send + Sync + 'static {
    fn list_harnesses(&self) -> Result<CapabilitiesResult, DelegationError>;
    fn spawn_subthread(&self, args: SpawnArgs) -> Result<SpawnResult, DelegationError>;
    fn message_subthread(&self, args: MessageArgs) -> Result<MessageResult, DelegationError>;
    fn list_subthreads(
        &self,
        args: ListSubthreadsArgs,
    ) -> Result<ListSubthreadsResult, DelegationError>;
    fn read_subthread(&self, args: ReadArgs) -> Result<ReadResult, DelegationError>;
    fn wait_subthread(
        &self,
        args: WaitArgs,
        disconnect: Arc<WaitCancelToken>,
    ) -> Result<WaitResult, DelegationError>;
    fn cancel_subthread(&self, args: CancelArgs) -> Result<CancelResult, DelegationError>;
}

pub struct AgentsMcpServer<P: AgentsOrchestrationPort> {
    port: Arc<P>,
}

impl<P: AgentsOrchestrationPort> AgentsMcpServer<P> {
    pub fn new(port: Arc<P>) -> Self {
        Self { port }
    }

    pub fn handle(&self, frame: &[u8]) -> Option<Vec<u8>> {
        self.handle_with_disconnect(frame, Arc::new(WaitCancelToken::new()))
    }

    pub fn handle_with_disconnect(
        &self,
        frame: &[u8],
        disconnect: Arc<WaitCancelToken>,
    ) -> Option<Vec<u8>> {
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
                "serverInfo": {"name": AGENTS_MCP_SERVER_NAME, "version": AGENTS_PROTOCOL_VERSION},
                "instructions": SERVER_INSTRUCTIONS
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": agents_mcp_tools() }),
            "tools/call" => self.handle_tool_call(envelope.params, disconnect),
            "resources/list" => json!({ "resources": [] }),
            "prompts/list" => json!({ "prompts": [] }),
            _ => return Some(rpc_error(&envelope.id, -32601, "Method not found")),
        };
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": envelope.id, "result": result})).ok()
    }

    pub fn call_tool(&self, name: &str, args: Value, disconnect: Arc<WaitCancelToken>) -> Value {
        let args = if args.is_null() { json!({}) } else { args };
        let outcome = match name {
            "sage_list_harnesses" => decode_tool(args, |_: EmptyArgs| self.port.list_harnesses()),
            "sage_spawn_subthread" => decode_tool(args, |a| self.port.spawn_subthread(a)),
            "sage_message_subthread" => decode_tool(args, |a| self.port.message_subthread(a)),
            "sage_list_subthreads" => decode_tool(args, |a| self.port.list_subthreads(a)),
            "sage_read_subthread" => decode_tool(args, |a| self.port.read_subthread(a)),
            "sage_wait_subthread" => decode_tool(args, |a| self.port.wait_subthread(a, disconnect)),
            "sage_cancel_subthread" => decode_tool(args, |a| self.port.cancel_subthread(a)),
            _ => Err(DelegationError::new(
                DelegationErrorCode::UnknownTool,
                format!("Unknown tool: {name}"),
            )),
        };
        match outcome {
            Ok(data) => wrap_success_envelope(data),
            Err(error) => wrap_error_envelope(&error),
        }
    }

    fn handle_tool_call(&self, params: Value, disconnect: Arc<WaitCancelToken>) -> Value {
        let (name, args) = match JsonRpcEnvelope::parse_tool_call_params(params) {
            Ok(parsed) => parsed,
            Err(err) => {
                return wrap_error_envelope(&DelegationError::invalid_arguments(err.to_string()));
            }
        };
        self.call_tool(&name, args, disconnect)
    }
}

fn encode_tool<T: Serialize>(result: Result<T, DelegationError>) -> Result<Value, DelegationError> {
    result.and_then(|v| {
        serde_json::to_value(v)
            .map_err(|e| DelegationError::new(DelegationErrorCode::Internal, e.to_string()))
    })
}

fn decode_tool<A: for<'de> Deserialize<'de>, T: Serialize>(
    args: Value,
    run: impl FnOnce(A) -> Result<T, DelegationError>,
) -> Result<Value, DelegationError> {
    let parsed = serde_json::from_value::<A>(args)
        .map_err(|e| DelegationError::invalid_arguments(format!("Invalid arguments: {e}")))?;
    encode_tool(run(parsed))
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    }))
    .unwrap_or_default()
}

impl<P: AgentsOrchestrationPort> sage_acp_core::AgentsCapability for AgentsMcpServer<P> {
    fn call(
        &self,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value, sage_acp_core::AgentsToolError> {
        let reply = self.call_tool(tool_name, arguments, Arc::new(WaitCancelToken::new()));
        let structured = reply
            .get("structuredContent")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if reply.get("isError").and_then(Value::as_bool) == Some(true) {
            let message = structured
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| structured.to_string());
            return Err(sage_acp_core::AgentsToolError::Execution(message));
        }
        Ok(structured)
    }
}
