use super::{
    BrowserCapability, BrowserFailure, BrowserRequest, BrowserResponse, BrowserScope, dispatch,
};
use crate::acp::artifacts::{
    ARTIFACT_MCP_FRAME_BYTES, ArtifactCapability, artifact_mcp_tools, is_artifact_tool,
};
use sage_core::limits::BROWSER_LIMITS;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, Write};
use std::sync::Arc;

mod artifacts;
mod auth;
mod developer;
mod pinned;
mod schema;
pub(super) use artifacts::read_bounded_line;
use artifacts::{call_artifact, json_rpc_error, valid_tools_list_params};
use schema::tools;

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
    arguments: Value,
    #[serde(default, rename = "_meta")]
    _meta: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolScope {
    #[serde(default)]
    tab_id: Option<u64>,
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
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

    /// A call is still admitted only by the permission gate.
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
        if value["jsonrpc"] == "2.0"
            && value.get("id").is_none()
            && value.get("method").and_then(Value::as_str).is_some()
        {
            // Calls are served serially on this pipe, so a cancellation frame
            // can only arrive after its request has finished. Unknown and
            // already-terminal notifications never require a response.
            return Ok(Vec::new());
        }
        let envelope: Envelope =
            serde_json::from_value(value).map_err(|_| BrowserMcpError::InvalidRequest)?;
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Err(BrowserMcpError::InvalidRequest);
        }
        let result = match envelope.method.as_str() {
            "initialize" => {
                if !envelope.params.is_object() {
                    return json_rpc_error(&envelope.id, -32602, "Invalid params");
                }
                json!({
                    "protocolVersion":"2025-06-18","capabilities":{"tools":{}},
                    "serverInfo":{"name":"sage-browser","version":env!("CARGO_PKG_VERSION")},
                    "instructions":pinned::SERVER_INSTRUCTIONS
                })
            }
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
                Err(BrowserMcpError::InvalidRequest) => {
                    return json_rpc_error(&envelope.id, -32602, "Invalid params");
                }
                Err(BrowserMcpError::InvalidActionShape) => {
                    return json_rpc_error(
                        &envelope.id,
                        -32602,
                        "Invalid params: action.kind is required; use action.kind, action.handle, and action.value directly for fill",
                    );
                }
                Err(BrowserMcpError::OutcomeUnknown) => json!({
                    "content":[{"type":"text","text":"The browser operation may have been issued, but its outcome is unknown. Do not retry automatically; inspect the page state first."}],
                    "isError":true
                }),
                Err(BrowserMcpError::Unavailable) => json!({
                    "content":[{"type":"text","text":"The browser operation failed or is unavailable. Inspect the page state before retrying."}],
                    "isError":true
                }),
                Err(BrowserMcpError::Capacity) => json!({
                    "content":[{"type":"text","text":"The browser operation exceeded a configured limit."}],
                    "isError":true
                }),
                Err(BrowserMcpError::Unauthorized) => json!({
                    "content":[{"type":"text","text":"Browser scope is not authorized for this session."}],
                    "isError":true
                }),
                Err(error) => return Err(error),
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

    fn call(&mut self, params: Value, frame_len: usize) -> Result<Value, BrowserMcpError> {
        if let Some(name) = params.get("name").and_then(Value::as_str)
            && is_artifact_tool(name)
        {
            return call_artifact(self.artifact_capability.as_deref(), params);
        }
        if frame_len > BROWSER_LIMITS.request_bytes {
            return Err(BrowserMcpError::Capacity);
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
        if !dispatched && let Some(request) = refusal {
            let failed = result
                .as_ref()
                .map_or(true, |response| response["isError"] == true);
            if failed {
                self.port.refused(&request, BrowserFailure::Denied);
            }
        }
        result
    }

    fn call_inner(
        &mut self,
        params: Value,
        dispatched: &mut bool,
    ) -> Result<Value, BrowserMcpError> {
        let call: CallParams =
            serde_json::from_value(params).map_err(|_| BrowserMcpError::InvalidRequest)?;
        if call.name == "listSurfaces" {
            return pinned::dispatch_list_surfaces(&self.port, &call.arguments);
        }
        let kind = match call.name.as_str() {
            "openTab" | "navigate" | "snapshotPage" | "act" | "waitFor" | "screenshot"
            | "readConsole" | "readNetwork" | "cdp" => call.name,
            _ => return Err(BrowserMcpError::InvalidRequest),
        };
        let mut arguments = call
            .arguments
            .as_object()
            .cloned()
            .ok_or(BrowserMcpError::InvalidRequest)?;
        let supplied_scope: ToolScope =
            serde_json::from_value(arguments.remove("scope").unwrap_or_else(|| json!({})))
                .map_err(|_| BrowserMcpError::InvalidRequest)?;
        if supplied_scope
            .session_id
            .as_deref()
            .is_some_and(|supplied| supplied != self.session_id)
        {
            return Err(BrowserMcpError::Unauthorized);
        }
        if let Some(app_id) = supplied_scope.app_id {
            let req = pinned::PinnedDispatch {
                session_id: &self.session_id,
                fixed_scope: self.fixed_scope.is_some(),
                tab_id_supplied: supplied_scope.tab_id.is_some(),
                app_id: &app_id,
                kind,
                arguments,
            };
            return pinned::dispatch_pinned_scope(&mut self.port, req, dispatched);
        }
        let tab_id = if kind == "openTab" {
            if supplied_scope.tab_id.is_some() {
                return Err(BrowserMcpError::InvalidRequest);
            }
            0
        } else {
            let Some(tab_id) = supplied_scope
                .tab_id
                .or_else(|| self.fixed_scope.as_ref().map(|scope| scope.tab_id))
                .or_else(|| self.port.attached_tab_id())
            else {
                return Ok(
                    json!({"content":[{"type":"text","text":"No browser tab attached; call openTab with an HTTP(S) URL, or ask the user to attach one."}],"isError":true}),
                );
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
            return Err(BrowserMcpError::Unauthorized);
        }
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
        let bytes = serde_json::to_vec(&json!({"scope":scope,"command":arguments}))
            .map_err(|_| BrowserMcpError::InvalidRequest)?;
        if bytes.len() > BROWSER_LIMITS.request_bytes {
            return Err(BrowserMcpError::Capacity);
        }
        let request: BrowserRequest =
            serde_json::from_slice(&bytes).map_err(|_| BrowserMcpError::InvalidRequest)?;
        if let Err(failure) = super::validate_request(&request) {
            *dispatched = true;
            self.port.refused(&request, failure);
            return Err(match failure {
                BrowserFailure::Capacity => BrowserMcpError::Capacity,
                _ => BrowserMcpError::InvalidRequest,
            });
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
            Err(super::BrowserFailure::NoAttachment) => return Ok(json!({"content":[{"type":"text","text":"No browser tab attached; call openTab with an HTTP(S) URL, or ask the user to attach one."}],"isError":true})),
            Err(super::BrowserFailure::UserControl) => return Ok(json!({"content":[{"type":"text","text":"The user took over this browser tab and has not handed it back. Do not retry now; tell the user you will continue once they hand the tab back."}],"isError":true})),
            Err(super::BrowserFailure::OutcomeUnknown) => return Ok(json!({"content":[{"type":"text","text":"The browser operation was issued, but its outcome is unknown. Do not retry automatically; inspect the page state first."}],"isError":true})),
            other => other,
        }.map_err(|failure| match failure {
            super::BrowserFailure::Capacity => BrowserMcpError::Capacity,
            super::BrowserFailure::Denied => BrowserMcpError::Unauthorized,
            super::BrowserFailure::InvalidRequest | super::BrowserFailure::StaleHandle => {
                BrowserMcpError::InvalidRequest
            }
            super::BrowserFailure::Unavailable => BrowserMcpError::Unavailable,
            super::BrowserFailure::OutcomeUnknown => BrowserMcpError::OutcomeUnknown,
            super::BrowserFailure::NoAttachment | super::BrowserFailure::UserControl => {
                BrowserMcpError::Unavailable
            }
        })?;
        let text = serde_json::to_string(&response).map_err(|_| BrowserMcpError::Unavailable)?;
        Ok(json!({"content":[{"type":"text","text":text}],"isError":false}))
    }

    pub fn serve_ndjson<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> Result<(), BrowserMcpError> {
        if !self.connected {
            return Err(BrowserMcpError::Unauthorized);
        }
        let limit = self.max_request_bytes();
        let mut frame = Vec::new();
        while read_bounded_line(reader, &mut frame, limit)? {
            let mut response = self.handle(&frame)?;
            if response.is_empty() {
                frame.clear();
                continue;
            }
            response.push(b'\n');
            writer
                .write_all(&response)
                .map_err(|_| BrowserMcpError::Unavailable)?;
            frame.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
pub mod transport;
