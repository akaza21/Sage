use base64::Engine;
use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};
use serde::{Deserialize, Serialize};

use crate::types::{
    TerminalError, TerminalHandle, TerminalOutputPage, TerminalRevision, TerminalScope,
    TerminalSessionId,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScopeWire {
    pub project_id: String,
    pub project_generation: String,
    pub chat_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HandleWire {
    pub session_id: String,
    pub revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CreateRequest {
    pub scope: ScopeWire,
    pub columns: u16,
    pub rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WriteRequest {
    pub scope: ScopeWire,
    pub handle: HandleWire,
    pub text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResizeRequest {
    pub scope: ScopeWire,
    pub handle: HandleWire,
    pub columns: u16,
    pub rows: u16,
}

fn default_wait() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadRequest {
    pub scope: ScopeWire,
    pub handle: HandleWire,
    pub cursor: String,
    #[serde(default = "default_wait")]
    pub wait: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CloseRequest {
    pub scope: ScopeWire,
    pub handle: HandleWire,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleResponse {
    pub session_id: String,
    pub revision: String,
    pub shell_path: String,
}

impl HandleResponse {
    pub fn new(handle: TerminalHandle, shell_path: String) -> Self {
        Self {
            session_id: handle.id.to_string(),
            revision: handle.revision.to_string(),
            shell_path,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResponse {
    pub bytes_base64: String,
    pub next_cursor: String,
    pub truncations: String,
    pub truncated: bool,
}

impl ReadResponse {
    pub fn from_page(page: TerminalOutputPage) -> Self {
        Self {
            bytes_base64: base64::engine::general_purpose::STANDARD.encode(page.bytes),
            next_cursor: page.next_cursor.to_string(),
            truncations: page.truncations.to_string(),
            truncated: page.truncated,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("terminal ipc error: {code}")]
pub struct TerminalIpcError {
    pub code: &'static str,
}

impl TerminalIpcError {
    pub fn new(code: &'static str) -> Self {
        Self { code }
    }
}

impl From<TerminalError> for TerminalIpcError {
    fn from(error: TerminalError) -> Self {
        Self::new(error.code())
    }
}

pub fn check_platform_available() -> Result<(), TerminalIpcError> {
    if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        Ok(())
    } else {
        Err(TerminalIpcError::new("unavailable"))
    }
}

pub fn parse_decimal(value: &str) -> Result<u64, TerminalIpcError> {
    if value.is_empty()
        || value.len() > 20
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(TerminalIpcError::new("invalid_request"));
    }
    value
        .parse()
        .map_err(|_| TerminalIpcError::new("invalid_request"))
}

impl ScopeWire {
    pub fn parse(self) -> Result<TerminalScope, TerminalIpcError> {
        Ok(TerminalScope {
            project: SageProjectId::parse(self.project_id)
                .map_err(|_| TerminalIpcError::new("invalid_request"))?,
            generation: ProjectGeneration::new(parse_decimal(&self.project_generation)?)
                .map_err(|_| TerminalIpcError::new("invalid_request"))?,
            chat: self
                .chat_id
                .map(SageChatId::parse)
                .transpose()
                .map_err(|_| TerminalIpcError::new("invalid_request"))?,
        })
    }
}

impl HandleWire {
    pub fn parse(self) -> Result<TerminalHandle, TerminalIpcError> {
        if self.session_id.len() != 36 {
            return Err(TerminalIpcError::new("invalid_request"));
        }
        let id = uuid::Uuid::parse_str(&self.session_id)
            .map_err(|_| TerminalIpcError::new("invalid_request"))?;
        if id.to_string() != self.session_id {
            return Err(TerminalIpcError::new("invalid_request"));
        }
        let revision = parse_decimal(&self.revision)?;
        if revision == 0 {
            return Err(TerminalIpcError::new("invalid_request"));
        }
        Ok(TerminalHandle {
            id: TerminalSessionId::from_uuid(id),
            revision: TerminalRevision::new(revision),
        })
    }
}
