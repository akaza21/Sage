use sage_acp_core::{AGENTS_MCP_SERVER_NAME, AgentsToolError, JsonRpcEnvelope};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::port::ServiceAgentsPort;
use super::schema::agents_mcp_tools;
use super::supervisor_wait::WaitCancelToken;
use super::wire::{
    AGENTS_PROTOCOL_VERSION, DelegationError, DelegationErrorCode, stamped, wrap_envelope,
};
use crate::mcp_rpc::{EmptyArgs, McpServerInfo, decode_tool};

const MAX_FRAME_BYTES: usize = 131_072;
pub const SERVER_INSTRUCTIONS: &str = "Completion wakes this chat. Do not poll. Use sage_list_harnesses to inspect capabilities, sage_spawn_subthread to start a child sub-agent, sage_read_subthread to inspect results, sage_message_subthread for follow-ups, sage_cancel_subthread to stop a child, sage_list_subthreads to list children, and sage_wait_subthread only when the current turn needs the result synchronously.";

pub struct AgentsMcpServer {
    port: ServiceAgentsPort,
}

impl AgentsMcpServer {
    pub fn new(port: ServiceAgentsPort) -> Self {
        Self { port }
    }

    pub fn handle(&self, frame: &[u8]) -> Option<Vec<u8>> {
        self.handle_with_disconnect(frame, &WaitCancelToken::default())
    }

    pub(super) fn handle_with_disconnect(
        &self,
        frame: &[u8],
        disconnect: &WaitCancelToken,
    ) -> Option<Vec<u8>> {
        let server = McpServerInfo {
            name: AGENTS_MCP_SERVER_NAME,
            version: AGENTS_PROTOCOL_VERSION,
            instructions: SERVER_INSTRUCTIONS.to_owned(),
            tools: agents_mcp_tools,
        };
        server.answer(frame, MAX_FRAME_BYTES, |params| {
            wrap_envelope(
                JsonRpcEnvelope::parse_tool_call_params(params)
                    .map_err(|error| DelegationError::invalid_arguments(error.to_string()))
                    .and_then(|(name, args)| self.call_tool(&name, args, disconnect)),
            )
        })
    }

    fn call_tool(
        &self,
        name: &str,
        args: Value,
        disconnect: &WaitCancelToken,
    ) -> Result<Value, DelegationError> {
        let args = if args.is_null() { json!({}) } else { args };
        match name {
            "sage_list_harnesses" => self.run(args, |port, _: EmptyArgs| port.list_harnesses()),
            "sage_spawn_subthread" => self.run(args, ServiceAgentsPort::spawn),
            "sage_message_subthread" => self.run(args, ServiceAgentsPort::message),
            "sage_list_subthreads" => self.run(args, ServiceAgentsPort::list_subthreads),
            "sage_read_subthread" => self.run(args, ServiceAgentsPort::read_subthread),
            "sage_wait_subthread" => self.run(args, |port, args| port.wait(&args, disconnect)),
            "sage_cancel_subthread" => self.run(args, ServiceAgentsPort::cancel),
            _ => Err(DelegationError::new(
                DelegationErrorCode::UnknownTool,
                format!("Unknown tool: {name}"),
            )),
        }
    }

    fn run<Args: DeserializeOwned, Answer: Serialize>(
        &self,
        args: Value,
        tool: impl FnOnce(&ServiceAgentsPort, Args) -> Result<Answer, DelegationError>,
    ) -> Result<Value, DelegationError> {
        decode_tool(args, DelegationError::invalid_arguments, |args| {
            self.port.ensure_caller_active()?;
            tool(&self.port, args)
        })
    }
}

impl sage_acp_core::AgentsCapability for AgentsMcpServer {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, AgentsToolError> {
        self.call_tool(tool_name, arguments, &WaitCancelToken::default())
            .map(stamped)
            .map_err(|error| AgentsToolError::Execution(error.message))
    }
}
