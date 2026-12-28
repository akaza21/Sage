use super::{
    BrowserCapability, BrowserFailure, BrowserRequest, BrowserResponse, BrowserScope, dispatch,
};
use sage_acp_core::JsonRpcEnvelope;
use sage_acp_core::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_SERVER_INSTRUCTIONS, ArtifactCapability, artifact_mcp_tools,
    is_artifact_tool,
};
use sage_core::limits::BROWSER_LIMITS;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

mod artifacts;
mod auth;
mod developer;
mod pinned;
mod schema;
pub(crate) use artifacts::read_bounded_line;
use artifacts::{
    CallFailure, call_artifact, json_rpc_error, mcp_tool_ok, tool_error, valid_tools_list_params,
};
use schema::{TOOLS, tools};

pub struct BrowserMcpToken(String);

pub struct BrowserMcpServer<P: BrowserCapability> {
    port: P,
    session_id: String,
    fixed_scope: Option<BrowserScope>,
    token_digest: [u8; 32],
    reconnect_digest: Option<[u8; 32]>,
    expires_at: Option<u64>,
    connected: bool,
    accepted_connections: u8,
    operation_observer: Option<Box<dyn BrowserOperationObserver + Send>>,
    developer_tools: Option<Box<dyn Fn() -> bool + Send>>,
    artifact_capability: Option<Arc<dyn ArtifactCapability>>,
}

pub trait BrowserOperationObserver {
    fn started(&mut self, request: &BrowserRequest) -> Result<(), BrowserMcpError>;
    fn finished(
        &mut self,
        request: &BrowserRequest,
        outcome: &Result<BrowserResponse, BrowserFailure>,
    ) -> Result<(), BrowserMcpError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMcpError {
    Unauthorized,
    Expired,
    InvalidRequest,
    InvalidActionShape,
    Capacity,
    Unavailable,
    OutcomeUnknown,
}

pub(crate) const MAX_SESSION_CONNECTIONS: u8 = 4;

const NO_TAB: &str =
    "No browser tab attached; call openTab with an HTTP(S) URL, or ask the user to attach one.";
const ISSUED_OUTCOME_UNKNOWN: &str = "The browser operation was issued, but its outcome is unknown. Do not retry automatically; inspect the page state first.";

impl From<BrowserFailure> for BrowserMcpError {
    fn from(failure: BrowserFailure) -> Self {
        match failure {
            BrowserFailure::Capacity => Self::Capacity,
            BrowserFailure::Denied => Self::Unauthorized,
            BrowserFailure::InvalidRequest | BrowserFailure::StaleHandle => Self::InvalidRequest,
            BrowserFailure::OutcomeUnknown => Self::OutcomeUnknown,
            BrowserFailure::Unavailable
            | BrowserFailure::NoAttachment
            | BrowserFailure::UserControl => Self::Unavailable,
        }
    }
}

fn rejected(failure: BrowserFailure) -> BrowserMcpError {
    match failure {
        BrowserFailure::Capacity => BrowserMcpError::Capacity,
        _ => BrowserMcpError::InvalidRequest,
    }
}

fn command_arguments(
    mut arguments: Map<String, Value>,
    kind: String,
) -> Result<Map<String, Value>, BrowserMcpError> {
    if arguments.contains_key("kind") {
        return Err(BrowserMcpError::InvalidRequest);
    }
    if kind == "act"
        && arguments
            .get("action")
            .and_then(Value::as_object)
            .is_some_and(|action| !action.contains_key("kind"))
    {
        return Err(BrowserMcpError::InvalidActionShape);
    }
    arguments.insert("kind".into(), Value::String(kind));
    Ok(arguments)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct ToolScope {
    tab_id: Option<u64>,
    app_id: Option<String>,
    session_id: Option<String>,
}

impl<P: BrowserCapability> BrowserMcpServer<P> {
    pub fn issue(port: P, scope: BrowserScope, now_ms: u64) -> (Self, BrowserMcpToken) {
        Self::issue_inner(port, scope.session_id.clone(), Some(scope), now_ms)
    }

    pub fn issue_for_session(port: P, session_id: String, now_ms: u64) -> (Self, BrowserMcpToken) {
        Self::issue_inner(port, session_id, None, now_ms)
    }

    fn issue_inner(
        port: P,
        session_id: String,
        fixed_scope: Option<BrowserScope>,
        now_ms: u64,
    ) -> (Self, BrowserMcpToken) {
        let token = BrowserMcpToken(format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        let token_digest = Sha256::digest(token.0.as_bytes()).into();
        let expires_at = fixed_scope.as_ref().map(|_| now_ms.saturating_add(60_000));
        let reconnect_digest = fixed_scope.is_none().then_some(token_digest);
        (
            Self {
                port,
                session_id,
                fixed_scope,
                token_digest,
                reconnect_digest,
                expires_at,
                connected: false,
                accepted_connections: 0,
                operation_observer: None,
                developer_tools: None,
                artifact_capability: None,
            },
            token,
        )
    }

    pub fn set_operation_observer(&mut self, observer: Box<dyn BrowserOperationObserver + Send>) {
        self.operation_observer = Some(observer);
    }

    pub fn set_developer_tools(&mut self, enabled: Box<dyn Fn() -> bool + Send>) {
        self.developer_tools = Some(enabled);
    }

    pub fn set_artifact_capability(&mut self, capability: Arc<dyn ArtifactCapability>) {
        self.artifact_capability = Some(capability);
    }

    pub(crate) fn max_request_bytes(&self) -> usize {
        if self.artifact_capability.is_some() {
            ARTIFACT_MCP_FRAME_BYTES
        } else {
            BROWSER_LIMITS.request_bytes
        }
    }

    pub fn handle(&mut self, frame: &[u8]) -> Result<Vec<u8>, BrowserMcpError> {
        if !self.connected {
            return Err(BrowserMcpError::Unauthorized);
        }
        if frame.len() > self.max_request_bytes() {
            return Err(BrowserMcpError::Capacity);
        }
        let value: Value =
            serde_json::from_slice(frame).map_err(|_| BrowserMcpError::InvalidRequest)?;
        if JsonRpcEnvelope::is_notification(&value) {
            return Ok(Vec::new());
        }
        let envelope: JsonRpcEnvelope =
            serde_json::from_value(value).map_err(|_| BrowserMcpError::InvalidRequest)?;
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Err(BrowserMcpError::InvalidRequest);
        }
        let result = match envelope.method.as_str() {
            "initialize" => {
                if !envelope.params.is_object() && !envelope.params.is_null() {
                    return json_rpc_error(&envelope.id, -32602, "Invalid params");
                }
                let instructions = if self.artifact_capability.is_some() {
                    format!(
                        "{} {ARTIFACT_SERVER_INSTRUCTIONS}",
                        pinned::SERVER_INSTRUCTIONS
                    )
                } else {
                    pinned::SERVER_INSTRUCTIONS.to_owned()
                };
                json!({
                    "protocolVersion": envelope.negotiated_protocol_version(),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "sage-browser", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": instructions
                })
            }
            "ping" => json!({}),
            "resources/list" => json!({"resources": []}),
            "prompts/list" => json!({"prompts": []}),
            "tools/list" => {
                if !valid_tools_list_params(&envelope.params) {
                    return json_rpc_error(&envelope.id, -32602, "Invalid params");
                }
                let developer = self
                    .developer_tools
                    .as_ref()
                    .is_some_and(|enabled| enabled());
                let mut listed = tools(developer);
                if self.artifact_capability.is_some() {
                    listed.extend(artifact_mcp_tools());
                }
                json!({"tools":listed})
            }
            "tools/call" => match self.call(envelope.params, frame.len()) {
                Ok(result) => result,
                Err(CallFailure::InvalidParams(detail)) => {
                    return json_rpc_error(&envelope.id, -32602, &detail);
                }
                Err(CallFailure::Protocol(error)) => tool_error(match error {
                    BrowserMcpError::InvalidRequest => {
                        return json_rpc_error(&envelope.id, -32602, "Invalid params");
                    }
                    BrowserMcpError::InvalidActionShape => {
                        return json_rpc_error(
                            &envelope.id,
                            -32602,
                            "Invalid params: action.kind is required; use action.kind, action.handle, and action.value directly for fill",
                        );
                    }
                    BrowserMcpError::OutcomeUnknown => {
                        "The browser operation may have been issued, but its outcome is unknown. Do not retry automatically; inspect the page state first."
                    }
                    BrowserMcpError::Unavailable => {
                        "The browser operation failed or is unavailable. Inspect the page state before retrying."
                    }
                    BrowserMcpError::Capacity => {
                        "The browser operation exceeded a configured limit."
                    }
                    BrowserMcpError::Unauthorized => {
                        "Browser scope is not authorized for this session."
                    }
                    BrowserMcpError::Expired => return Err(error),
                }),
            },
            _ => return json_rpc_error(&envelope.id, -32601, "Method not found"),
        };
        let response =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":envelope.id,"result":result}))
                .map_err(|_| BrowserMcpError::Unavailable)?;
        if response.len() > BROWSER_LIMITS.result_bytes {
            return Err(BrowserMcpError::Capacity);
        }
        Ok(response)
    }

    fn call(&mut self, params: Value, frame_len: usize) -> Result<Value, CallFailure> {
        if let Some(name) = params.get("name").and_then(Value::as_str)
            && is_artifact_tool(name)
        {
            return call_artifact(self.artifact_capability.as_deref(), params);
        }
        if frame_len > BROWSER_LIMITS.request_bytes {
            return Err(BrowserMcpError::Capacity.into());
        }
        let refusal = developer::preflight_request(
            &params,
            &self.session_id,
            self.fixed_scope
                .as_ref()
                .map(|scope| scope.tab_id)
                .or_else(|| self.port.attached_tab_id()),
        );
        let mut dispatched = false;
        let result = self.call_inner(params, &mut dispatched);
        if !dispatched
            && let Some(request) = refusal
            && result
                .as_ref()
                .map_or(true, |response| response["isError"] == true)
        {
            self.port.refused(&request, BrowserFailure::Denied);
        }
        result
    }

    fn call_inner(&mut self, params: Value, dispatched: &mut bool) -> Result<Value, CallFailure> {
        let (name, args_value) = JsonRpcEnvelope::parse_tool_call_params(params)
            .map_err(|err| CallFailure::InvalidParams(err.to_string()))?;
        if name == "listSurfaces" {
            return pinned::list_surfaces(&self.port, &args_value);
        }
        if name != "cdp" && !TOOLS.contains(&name.as_str()) {
            return Err(CallFailure::InvalidParams(format!("Unknown tool: {name}")));
        }
        let kind = name;
        let mut arguments = args_value
            .as_object()
            .cloned()
            .ok_or(BrowserMcpError::InvalidRequest)?;
        let scope_value = match arguments.remove("scope") {
            Some(Value::Null) | None => json!({}),
            Some(other) => other,
        };
        let supplied_scope: ToolScope = serde_json::from_value(scope_value)
            .map_err(|err| CallFailure::InvalidParams(format!("Invalid scope: {err}")))?;
        if supplied_scope
            .session_id
            .as_deref()
            .is_some_and(|supplied| supplied != self.session_id)
        {
            return Err(BrowserMcpError::Unauthorized.into());
        }
        if let Some(app_id) = supplied_scope.app_id {
            if kind == "openTab" || supplied_scope.tab_id.is_some() {
                return Err(BrowserMcpError::InvalidRequest.into());
            }
            if self.fixed_scope.is_some() {
                return Err(BrowserMcpError::Unauthorized.into());
            }
            *dispatched = true;
            return pinned::perform(&mut self.port, &self.session_id, &app_id, kind, arguments);
        }
        let tab_id = if kind == "openTab" {
            if supplied_scope.tab_id.is_some() {
                return Err(BrowserMcpError::InvalidRequest.into());
            }
            0
        } else {
            let Some(tab_id) = supplied_scope
                .tab_id
                .or_else(|| self.fixed_scope.as_ref().map(|scope| scope.tab_id))
                .or_else(|| self.port.attached_tab_id())
            else {
                return Ok(tool_error(NO_TAB));
            };
            tab_id
        };
        let scope = BrowserScope {
            session_id: self.session_id.clone(),
            tab_id,
        };
        if self
            .fixed_scope
            .as_ref()
            .is_some_and(|fixed| fixed != &scope)
        {
            return Err(BrowserMcpError::Unauthorized.into());
        }
        let arguments = command_arguments(arguments, kind)?;
        let bytes = serde_json::to_vec(&json!({"scope":scope,"command":arguments}))
            .map_err(|_| BrowserMcpError::InvalidRequest)?;
        if bytes.len() > BROWSER_LIMITS.request_bytes {
            return Err(BrowserMcpError::Capacity.into());
        }
        let request: BrowserRequest = serde_json::from_slice(&bytes)
            .map_err(|err| CallFailure::InvalidParams(format!("Invalid params: {err}")))?;
        if let Err(failure) = super::validate_request(&request) {
            *dispatched = true;
            self.port.refused(&request, failure);
            return Err(rejected(failure).into());
        }
        if let Some(observer) = self.operation_observer.as_mut() {
            observer.started(&request)?;
        }
        *dispatched = true;
        let outcome = dispatch(&mut self.port, request.clone());
        if let Some(observer) = self.operation_observer.as_mut() {
            observer.finished(&request, &outcome)?;
        }
        let response = match outcome {
            Ok(response) => response,
            Err(BrowserFailure::NoAttachment) => return Ok(tool_error(NO_TAB)),
            Err(BrowserFailure::UserControl) => {
                return Ok(tool_error(
                    "The user took over this browser tab and has not handed it back. Do not retry now; tell the user you will continue once they hand the tab back.",
                ));
            }
            Err(BrowserFailure::OutcomeUnknown) => return Ok(tool_error(ISSUED_OUTCOME_UNKNOWN)),
            Err(failure) => return Err(BrowserMcpError::from(failure).into()),
        };
        let value = serde_json::to_value(&response).map_err(|_| BrowserMcpError::Unavailable)?;
        mcp_tool_ok(&value).map_err(Into::into)
    }
}

pub(crate) mod transport;
