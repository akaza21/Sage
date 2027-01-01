use serde_json::{Value, json};

use super::profile::StandardAcpProfile;
use sage_acp_core::{McpAdmission, MessageFields};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    New,
    Initializing,
    Ready,
    OpeningSession,
    Active,
}

pub struct StandardAcpHandshake {
    profile: &'static StandardAcpProfile,
    stage: Stage,
    mcp: McpAdmission,
    session_request_id: u64,
    asked_again: bool,
}

impl StandardAcpHandshake {
    pub fn new(profile: &'static StandardAcpProfile) -> Self {
        Self {
            profile,
            stage: Stage::New,
            mcp: McpAdmission::default(),
            session_request_id: 2,
            asked_again: false,
        }
    }

    pub fn with_mcp(profile: &'static StandardAcpProfile, mcp: McpAdmission) -> Self {
        Self {
            mcp,
            ..Self::new(profile)
        }
    }

    pub(crate) fn has_http_or_sse_mcp(&self) -> bool {
        self.mcp.has_http_or_sse()
    }

    pub(crate) fn mcp_servers_value(&self) -> Value {
        json!(self.mcp.wire())
    }

    pub fn initialize(&mut self) -> Result<Value, StandardAcpHandshakeError> {
        if self.stage != Stage::New {
            return Err(StandardAcpHandshakeError::Operation);
        }
        self.stage = Stage::Initializing;
        let mut capabilities = json!({
            "fs": {
                "readTextFile": self.profile.client_capabilities.read_text_file,
                "writeTextFile": self.profile.client_capabilities.write_text_file,
            },
            "auth": {
                "terminal": true
            },
            "session": {
                "cursors": {}
            }
        });
        if self.profile.elicitation {
            capabilities["terminal"] = Value::Bool(false);
            capabilities["elicitation"] = sage_acp_core::client_capability();
        }
        Ok(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": capabilities,
                "clientInfo": { "name": "Sage", "version": env!("CARGO_PKG_VERSION") }
            }
        }))
    }

    pub fn accept_initialize(&mut self, response: &Value) -> Result<(), StandardAcpHandshakeError> {
        if self.stage != Stage::Initializing
            || response.number("id") != Some(1)
            || response
                .get("result")
                .and_then(|result| result.get("protocolVersion"))
                .and_then(Value::as_u64)
                != Some(1)
        {
            return Err(StandardAcpHandshakeError::Frame);
        }
        self.stage = Stage::Ready;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new_session(&mut self, cwd: &str) -> Result<Value, StandardAcpHandshakeError> {
        self.new_session_with_dirs(cwd, &[])
    }

    pub(crate) fn new_session_with_dirs(
        &mut self,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        if self.stage != Stage::Ready || cwd.is_empty() {
            return Err(StandardAcpHandshakeError::Operation);
        }
        self.stage = Stage::OpeningSession;
        let mut params = json!({ "cwd": cwd, "mcpServers": self.mcp.wire() });
        if !additional_dirs.is_empty() {
            params["additionalDirectories"] = json!(additional_dirs);
        }
        Ok(json!({
            "jsonrpc": "2.0",
            "id": self.session_request_id,
            "method": "session/new",
            "params": params
        }))
    }

    pub fn resume_session(
        &mut self,
        session_id: &str,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        self.open_existing_session("session/resume", session_id, cwd, additional_dirs)
    }

    pub fn load_session(
        &mut self,
        session_id: &str,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        self.open_existing_session("session/load", session_id, cwd, additional_dirs)
    }

    fn open_existing_session(
        &mut self,
        method: &str,
        session_id: &str,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        if self.stage != Stage::Ready || session_id.is_empty() || cwd.is_empty() {
            return Err(StandardAcpHandshakeError::Operation);
        }
        self.stage = Stage::OpeningSession;
        let mut params = json!({
            "sessionId": session_id,
            "cwd": cwd,
            "mcpServers": self.mcp.wire(),
        });
        if !additional_dirs.is_empty() {
            params["additionalDirectories"] = json!(additional_dirs);
        }
        Ok(json!({
            "jsonrpc": "2.0",
            "id": self.session_request_id,
            "method": method,
            "params": params
        }))
    }

    pub(crate) fn accept_new_session(
        &mut self,
        response: &Value,
    ) -> Result<String, StandardAcpHandshakeError> {
        self.accept_session_response(response, None)
    }

    pub(crate) fn accept_existing_session(
        &mut self,
        response: &Value,
        expected_id: &str,
    ) -> Result<String, StandardAcpHandshakeError> {
        self.accept_session_response(response, Some(expected_id))
    }

    fn accept_session_response(
        &mut self,
        response: &Value,
        expected_id: Option<&str>,
    ) -> Result<String, StandardAcpHandshakeError> {
        if self.stage != Stage::OpeningSession
            || response.number("id") != Some(self.session_request_id)
        {
            return Err(StandardAcpHandshakeError::Frame);
        }
        if auth_refusal(response) {
            self.stage = Stage::Ready;
            return Err(StandardAcpHandshakeError::SignInRequired);
        }
        if expected_id.is_some() && (session_not_found(response) || session_unread(response)) {
            self.stage = Stage::Ready;
            if session_unread(response) && !std::mem::replace(&mut self.asked_again, true) {
                return Err(StandardAcpHandshakeError::SessionUnread);
            }
            return Err(StandardAcpHandshakeError::SessionNotFound);
        }
        let result = response
            .get("result")
            .filter(|value| value.is_object())
            .ok_or(StandardAcpHandshakeError::Frame)?;
        let session_id = match result
            .text("sessionId")
            .filter(|value| !value.is_empty() && value.len() <= 512)
        {
            Some(id) => id.to_owned(),
            None => expected_id
                .filter(|value| !value.is_empty() && value.len() <= 512)
                .ok_or(StandardAcpHandshakeError::Frame)?
                .to_owned(),
        };
        self.stage = Stage::Active;
        Ok(session_id)
    }

    pub(crate) fn reopen_session_as(&mut self, id: u64) -> Result<(), StandardAcpHandshakeError> {
        if self.stage != Stage::Ready || id <= self.session_request_id {
            return Err(StandardAcpHandshakeError::Operation);
        }
        self.session_request_id = id;
        Ok(())
    }
}

fn auth_refusal(response: &Value) -> bool {
    response
        .get("error")
        .filter(|error| error.get("code").and_then(Value::as_i64) == Some(-32000))
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|message| {
            message.len() <= 512
                && message.split_ascii_whitespace().any(|word| {
                    matches!(
                        word.to_ascii_lowercase().as_str(),
                        "auth" | "authentication" | "login" | "signin" | "sign-in"
                    )
                })
        })
}

fn session_unread(response: &Value) -> bool {
    let service = response.pointer("/error/data/service");
    response.pointer("/error/code").and_then(Value::as_i64) == Some(-32603)
        && service.and_then(Value::as_str) == Some("session")
}

fn session_not_found(response: &Value) -> bool {
    let Some(error) = response.get("error") else {
        return false;
    };
    let code = error.get("code").and_then(Value::as_i64);
    let Some(message) = error.text("message") else {
        return false;
    };
    if message.len() > 512 || !matches!(code, Some(-32600 | -32002 | -32602)) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("not found")
        || lower.contains("no rollout")
        || lower.contains("unknown session")
        || lower.contains("unknown thread")
        || lower.contains("no such session")
        || lower.contains("does not exist")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StandardAcpHandshakeError {
    #[error("standard ACP frame is invalid")]
    Frame,
    #[error("standard ACP operation is unavailable in the current state")]
    Operation,
    #[error("standard ACP harness requires sign-in")]
    SignInRequired,
    #[error("standard ACP session was not found")]
    SessionNotFound,
    #[error("standard ACP harness could not read the session")]
    SessionUnread,
}
