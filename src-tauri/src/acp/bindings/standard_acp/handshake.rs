use serde_json::{Value, json};

use super::profile::StandardAcpProfile;
use crate::acp::mcp::McpAdmission;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    New,
    Initializing,
    Ready,
    OpeningSession,
    Active,
}

pub(crate) struct StandardAcpHandshake {
    profile: &'static StandardAcpProfile,
    stage: Stage,
    mcp: McpAdmission,
    session_request_id: u64,
}

impl StandardAcpHandshake {
    pub(crate) fn new(profile: &'static StandardAcpProfile) -> Self {
        Self {
            profile,
            stage: Stage::New,
            mcp: McpAdmission::default(),
            session_request_id: 2,
        }
    }

    pub(crate) fn with_mcp(profile: &'static StandardAcpProfile, mcp: McpAdmission) -> Self {
        Self {
            mcp,
            ..Self::new(profile)
        }
    }

    pub(crate) fn has_http_or_sse_mcp(&self) -> bool {
        self.mcp.has_http_or_sse()
    }

    pub(crate) fn initialize(&mut self) -> Result<Value, StandardAcpHandshakeError> {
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
            }
        });
        if self.profile.elicitation {
            capabilities["terminal"] = Value::Bool(false);
            capabilities["elicitation"] = super::elicitation::client_capability();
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

    pub(crate) fn accept_initialize(
        &mut self,
        response: &Value,
    ) -> Result<(), StandardAcpHandshakeError> {
        if self.stage != Stage::Initializing
            || response.get("id").and_then(Value::as_u64) != Some(1)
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

    #[cfg(test)]
    pub(crate) fn new_session(&mut self, cwd: &str) -> Result<Value, StandardAcpHandshakeError> {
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

    pub(crate) fn resume_session(
        &mut self,
        session_id: &str,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        self.open_existing_session("session/resume", session_id, cwd, additional_dirs)
    }

    pub(crate) fn load_session(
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
            || response.get("id").and_then(Value::as_u64) != Some(self.session_request_id)
        {
            return Err(StandardAcpHandshakeError::Frame);
        }
        if auth_refusal(response) {
            self.stage = Stage::Ready;
            return Err(StandardAcpHandshakeError::SignInRequired);
        }
        let result = response
            .get("result")
            .filter(|value| value.is_object())
            .ok_or(StandardAcpHandshakeError::Frame)?;
        let session_id = match result
            .get("sessionId")
            .and_then(Value::as_str)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StandardAcpHandshakeError {
    #[error("standard ACP frame is invalid")]
    Frame,
    #[error("standard ACP operation is unavailable in the current state")]
    Operation,
    #[error("standard ACP harness requires sign-in")]
    SignInRequired,
}
