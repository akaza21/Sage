use serde_json::{Value, json};

use sage_acp_core::{MAX_HARNESS_BROWSE_URL_BYTES, Prompt};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{ExternalId, ModelId},
};
use sage_core::limits::LIMITS;

use super::CODEX_BROWSE_TOOL_NAME;
use super::manifest::Platform;
use super::turn_policy::{TurnPolicySurface, TurnSettings, turn_policy, validate_turn_policy};

const APPROVAL_POLICY_ASK: &str = "on-request";
const SANDBOX_READ_ONLY: &str = "read-only";

mod native_read;
mod prompt_input;
mod session_action;
mod skills;

use prompt_input::prompt_input;

const JSON_PAYLOAD_BYTES: usize = LIMITS.wire.frame_bytes as usize - 1;

const OPTED_OUT_NOTIFICATIONS: [&str; 2] = ["turn/diff/updated", "item/fileChange/outputDelta"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppServerClientIdentity {
    pub name: &'static str,
    pub title: &'static str,
    pub version: &'static str,
}

pub(crate) const APP_SERVER_CLIENT_IDENTITY: AppServerClientIdentity = AppServerClientIdentity {
    name: "sage",
    title: "Sage",
    version: env!("CARGO_PKG_VERSION"),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeProjectRoot(String);

impl NativeProjectRoot {
    pub fn new(platform: Platform, value: String) -> Result<Self, RequestError> {
        if value.is_empty()
            || value.len() > LIMITS.wire.absolute_path_bytes_native_only as usize
            || !is_absolute_normalized(platform, &value)
        {
            return Err(RequestError::InvalidNativePath);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Initialize,
    Start,
    Resume,
    Read,
    TurnsList,
    SessionList,
    Fork,
    ForkArchive,
    ForkUnarchive,
    ForkDelete,
    Models,
    TurnStart,
    Review,
    Compact,
    Steer,
    Interrupt,
    Unsubscribe,
    GoalGet,
    GoalPause,
    GoalClear,
    RateLimitsRead,
    TerminalsList,
    TerminalsStop,
    TerminalsStopAll,
    SkillsList,
    ThreadRevert,
    McpList,
    McpListRefresh,
    McpReload,
    McpSignIn,
}

impl RequestKind {
    pub(crate) const fn method(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::Start => "thread/start",
            Self::Resume => "thread/resume",
            Self::Read => "thread/read",
            Self::TurnsList => "thread/turns/list",
            Self::SessionList => "thread/list",
            Self::Fork => "thread/fork",
            Self::Models => "model/list",
            Self::TurnStart => "turn/start",
            Self::Review => "review/start",
            Self::Compact => "thread/compact/start",
            Self::Steer => "turn/steer",
            Self::Interrupt => "turn/interrupt",
            Self::Unsubscribe => "thread/unsubscribe",
            Self::ForkArchive => "thread/archive",
            Self::ForkUnarchive => "thread/unarchive",
            Self::ForkDelete => "thread/delete",
            Self::GoalGet => "thread/goal/get",
            Self::GoalPause => "thread/goal/set",
            Self::GoalClear => "thread/goal/clear",
            Self::RateLimitsRead => "account/rateLimits/read",
            Self::TerminalsList => "thread/backgroundTerminals/list",
            Self::TerminalsStop => "thread/backgroundTerminals/terminate",
            Self::TerminalsStopAll => "thread/backgroundTerminals/clean",
            Self::SkillsList => "skills/list",
            Self::ThreadRevert => "thread/revert",
            Self::McpList | Self::McpListRefresh => "mcpServerStatus/list",
            Self::McpReload => "config/mcpServer/reload",
            Self::McpSignIn => "mcpServer/oauth/login",
        }
    }

    pub fn starts_turn(self) -> bool {
        matches!(self, Self::TurnStart | Self::Review | Self::Compact)
    }

    pub(crate) fn is_native_read(self) -> bool {
        matches!(self, Self::TurnsList | Self::SessionList)
    }

    pub(crate) fn is_terminals(self) -> bool {
        matches!(
            self,
            Self::TerminalsList | Self::TerminalsStop | Self::TerminalsStopAll
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingRequest {
    pub id: u64,
    pub kind: RequestKind,
    pub bytes: Vec<u8>,
}

impl OutgoingRequest {
    pub(crate) fn with_config(self, config: Value) -> Result<Self, RequestError> {
        let mut params = self.params()?;
        params["config"] = config;
        Self::build(self.id, self.kind, params)
    }

    fn params(&self) -> Result<Value, RequestError> {
        serde_json::from_slice(&self.bytes)
            .map(|mut request: Value| request["params"].take())
            .map_err(|_| RequestError::Encoding)
    }

    pub fn build(id: u64, kind: RequestKind, params: Value) -> Result<Self, RequestError> {
        if id > i64::MAX as u64 {
            return Err(RequestError::InvalidId);
        }
        let request = json!({"id": id, "method": kind.method(), "params": params});
        let bytes = serde_json::to_vec(&request).map_err(|_| RequestError::Encoding)?;
        let limit = if kind == RequestKind::TurnStart {
            sage_core::limits::PROMPT_FRAME_BYTES - 1
        } else {
            JSON_PAYLOAD_BYTES
        };
        if bytes.len() > limit {
            return Err(RequestError::FrameBytes);
        }
        Ok(Self { id, kind, bytes })
    }

    pub(crate) fn on_thread(
        id: u64,
        kind: RequestKind,
        thread_id: &ExternalId,
        params: Value,
    ) -> Result<Self, RequestError> {
        let mut request = json!({"threadId": thread_id.as_str()});
        if let (Value::Object(request), Value::Object(params)) = (&mut request, params) {
            request.extend(params);
        }
        Self::build(id, kind, request)
    }

    pub fn initialize(id: u64) -> Result<Self, RequestError> {
        let client = APP_SERVER_CLIENT_IDENTITY;
        Self::build(
            id,
            RequestKind::Initialize,
            json!({
                "clientInfo": {
                    "name": client.name,
                    "title": client.title,
                    "version": client.version
                },
                "capabilities": {
                    "experimentalApi": true,
                    "optOutNotificationMethods": OPTED_OUT_NOTIFICATIONS
                }
            }),
        )
    }

    pub fn start(
        id: u64,
        root: &NativeProjectRoot,
        model: Option<&ModelId>,
    ) -> Result<Self, RequestError> {
        Self::build(
            id,
            RequestKind::Start,
            json!({
                "model": model.map(RequiredText::as_str),
                "cwd": root.as_str(),
                "approvalPolicy": APPROVAL_POLICY_ASK,
                "sandbox": SANDBOX_READ_ONLY,
                "ephemeral": false,
                "dynamicTools": codex_dynamic_tools()
            }),
        )
    }

    pub fn resume(
        id: u64,
        thread_id: &ExternalId,
        root: &NativeProjectRoot,
        model: Option<&ModelId>,
    ) -> Result<Self, RequestError> {
        Self::on_thread(
            id,
            RequestKind::Resume,
            thread_id,
            json!({
                "model": model.map(RequiredText::as_str),
                "cwd": root.as_str(),
                "approvalPolicy": APPROVAL_POLICY_ASK,
                "sandbox": SANDBOX_READ_ONLY,
                "excludeTurns": true
            }),
        )
    }

    pub fn read(id: u64, thread_id: &ExternalId) -> Result<Self, RequestError> {
        let params = json!({"includeTurns": false});
        Self::on_thread(id, RequestKind::Read, thread_id, params)
    }

    pub fn fork(
        id: u64,
        thread_id: &ExternalId,
        root: Option<&NativeProjectRoot>,
        last_turn_id: Option<&str>,
    ) -> Result<Self, RequestError> {
        let mut params = json!({
            "approvalPolicy": APPROVAL_POLICY_ASK,
            "sandbox": SANDBOX_READ_ONLY,
            "excludeTurns": true,
            "ephemeral": false
        });
        if let Some(root) = root {
            params["cwd"] = json!(root.as_str());
        }
        if let Some(last_turn) = last_turn_id {
            params["lastTurnId"] = json!(last_turn);
        }
        Self::on_thread(id, RequestKind::Fork, thread_id, params)
    }

    pub fn models(id: u64, cursor: Option<&RequiredText<512>>) -> Result<Self, RequestError> {
        Self::build(
            id,
            RequestKind::Models,
            json!({
                "cursor": cursor.map(RequiredText::as_str),
                "limit": 128,
                "includeHidden": false
            }),
        )
    }

    pub(crate) fn turn_start_with_access_mode(
        id: u64,
        thread_id: &ExternalId,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
        surface: TurnPolicySurface,
        settings: TurnSettings<'_>,
    ) -> Result<Self, RequestError> {
        let policy = turn_policy(surface, access_mode)?;
        validate_turn_policy(surface, access_mode, policy)?;
        let mut sandbox_policy = json!({"type": policy.sandbox});
        if let Some(network_access) = policy.network_access {
            sandbox_policy["networkAccess"] = json!(network_access);
        }
        let mut params = json!({
            "clientUserMessageId": client_message_id.as_str(),
            "input": prompt_input(prompt)?,
            "approvalPolicy": policy.approval.wire(),
            "approvalsReviewer": policy.reviewer,
            "sandboxPolicy": sandbox_policy
        });
        settings.write_into(&mut params)?;
        Self::on_thread(id, RequestKind::TurnStart, thread_id, params)
    }

    pub fn interrupt(
        id: u64,
        thread_id: &ExternalId,
        turn_id: &ExternalId,
    ) -> Result<Self, RequestError> {
        let params = json!({"turnId": turn_id.as_str()});
        Self::on_thread(id, RequestKind::Interrupt, thread_id, params)
    }

    pub fn steer(
        id: u64,
        thread_id: &ExternalId,
        turn_id: &ExternalId,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
    ) -> Result<Self, RequestError> {
        Self::on_thread(
            id,
            RequestKind::Steer,
            thread_id,
            json!({
                "expectedTurnId": turn_id.as_str(),
                "clientUserMessageId": client_message_id.as_str(),
                "input": prompt_input(prompt)?
            }),
        )
    }
}

pub(crate) fn initialized_notification() -> Vec<u8> {
    br#"{"method":"initialized"}"#.to_vec()
}

fn codex_dynamic_tools() -> Vec<Value> {
    vec![json!({
        "type": "function",
        "name": CODEX_BROWSE_TOOL_NAME,
        "description": "Open a Sage Preview URL. Only loopback HTTP(S) URLs with an explicit port are allowed.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["url"],
            "properties": {
                "url": {"type": "string", "maxLength": MAX_HARNESS_BROWSE_URL_BYTES}
            }
        }
    })]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("the selected access mode is not admitted by this Codex binding")]
    UnsupportedAccessMode,
    #[error("request id is outside the admitted integer range")]
    InvalidId,
    #[error("native project path is not absolute and normalized")]
    InvalidNativePath,
    #[error("request serialization failed")]
    Encoding,
    #[error("request exceeds the frame byte limit")]
    FrameBytes,
}

fn is_absolute_normalized(platform: Platform, value: &str) -> bool {
    match platform {
        Platform::WindowsX86_64 => {
            let bytes = value.as_bytes();
            bytes.len() >= 4
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
                && !value.contains('/')
                && !value.split('\\').enumerate().any(|(index, part)| {
                    part.is_empty()
                        || matches!(part, "." | "..")
                        || (index == 0 && part.len() != 2)
                        || (index > 0
                            && (part.contains(':') || part.ends_with('.') || part.ends_with(' ')))
                })
        }
        Platform::LinuxX86_64 | Platform::MacosAarch64 | Platform::MacosX86_64 => {
            value.starts_with('/')
                && !value
                    .split('/')
                    .skip(1)
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
        }
    }
}
