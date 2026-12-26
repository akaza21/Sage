use serde_json::{Value, json};

use super::profile::StandardAcpProfile;
use sage_acp_core::{AdapterRuntimeError, McpAdmission, MessageFields};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    New,
    Initializing,
    Ready,
    OpeningSession,
    Active,
}

pub(crate) fn request_frame(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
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
            }
        });
        if self.profile.elicitation {
            capabilities["terminal"] = Value::Bool(false);
            capabilities["elicitation"] = sage_acp_core::client_capability();
        }
        Ok(request_frame(
            1,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": capabilities,
                "clientInfo": { "name": "Sage", "version": env!("CARGO_PKG_VERSION") }
            }),
        ))
    }

    pub fn accept_initialize(&mut self, response: &Value) -> Result<(), StandardAcpHandshakeError> {
        if self.stage != Stage::Initializing
            || response.number("id") != Some(1)
            || response
                .get("result")
                .and_then(|result| result.number("protocolVersion"))
                != Some(1)
        {
            return Err(StandardAcpHandshakeError::Frame);
        }
        self.stage = Stage::Ready;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new_session(&mut self, cwd: &str) -> Result<Value, StandardAcpHandshakeError> {
        self.open_session("session/new", None, cwd, &[])
    }

    pub fn resume_session(
        &mut self,
        session_id: &str,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        self.open_session("session/resume", Some(session_id), cwd, additional_dirs)
    }

    pub(crate) fn open_session(
        &mut self,
        method: &str,
        session_id: Option<&str>,
        cwd: &str,
        additional_dirs: &[String],
    ) -> Result<Value, StandardAcpHandshakeError> {
        if self.stage != Stage::Ready || session_id == Some("") || cwd.is_empty() {
            return Err(StandardAcpHandshakeError::Operation);
        }
        self.stage = Stage::OpeningSession;
        let mut params = json!({});
        if let Some(session_id) = session_id {
            params["sessionId"] = json!(session_id);
        }
        params["cwd"] = json!(cwd);
        params["mcpServers"] = json!(self.mcp.wire());
        if !additional_dirs.is_empty() {
            params["additionalDirectories"] = json!(additional_dirs);
        }
        Ok(request_frame(self.session_request_id, method, params))
    }

    pub(crate) fn accept_session(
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
        let session_id = result
            .text("sessionId")
            .into_iter()
            .chain(expected_id)
            .find(|id| !id.is_empty() && id.len() <= 512)
            .ok_or(StandardAcpHandshakeError::Frame)?
            .to_owned();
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
    refusal(response, &[-32000]).is_some_and(|message| {
        message.split_ascii_whitespace().any(|word| {
            matches!(
                word,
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
    refusal(response, &[-32600, -32002, -32602]).is_some_and(|message| {
        [
            "not found",
            "no rollout",
            "unknown session",
            "unknown thread",
            "no such session",
            "does not exist",
        ]
        .iter()
        .any(|phrase| message.contains(phrase))
    })
}

fn refusal(response: &Value, codes: &[i64]) -> Option<String> {
    let error = response.get("error")?;
    let message = error.text("message")?;
    (codes.contains(&error.get("code")?.as_i64()?) && message.len() <= 512)
        .then(|| message.to_ascii_lowercase())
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

impl From<StandardAcpHandshakeError> for AdapterRuntimeError {
    fn from(error: StandardAcpHandshakeError) -> Self {
        match error {
            StandardAcpHandshakeError::SignInRequired => Self::SignInRequired,
            StandardAcpHandshakeError::SessionNotFound => Self::SessionNotFound,
            StandardAcpHandshakeError::Frame
            | StandardAcpHandshakeError::Operation
            | StandardAcpHandshakeError::SessionUnread => Self::Frame,
        }
    }
}
