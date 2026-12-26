use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppError;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{
    DelegatedSubthreadSummary, DelegationStoreError, DeliveryState, SubthreadState, WaitReason,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const AGENTS_PROTOCOL_VERSION: &str = "sage-agents/2";
pub(crate) const MAX_PROMPT_BYTES: usize = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationErrorCode {
    InvalidArguments,
    UnknownTool,
    ParentNotActive,
    NotFound,
    HarnessNotAdmitted,
    ModelUnavailable,
    CapDepth,
    CapActiveParent,
    CapActiveGlobal,
    CapLifetime,
    CapLiveTrees,
    WriterBusy,
    WorktreeUnavailable,
    SpawnDeclined,
    RequestIdConflict,
    QueueFull,
    CursorExpired,
    Terminal,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct DelegationError {
    pub code: DelegationErrorCode,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl DelegationError {
    pub fn new(code: DelegationErrorCode, message: impl Into<String>) -> Self {
        use DelegationErrorCode as Code;
        Self {
            code,
            message: message.into(),
            retryable: matches!(
                code,
                Code::CapActiveParent
                    | Code::CapActiveGlobal
                    | Code::CapLiveTrees
                    | Code::WriterBusy
                    | Code::QueueFull
                    | Code::Internal
            ),
            retry_after_ms: None,
            details: None,
        }
    }

    pub(crate) fn invalid_arguments(message: impl Into<String>) -> Self {
        Self::new(DelegationErrorCode::InvalidArguments, message)
    }

    pub(crate) fn unknown(what: &str, value: &str) -> Self {
        Self::invalid_arguments(format!("Invalid {what} '{value}'"))
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::new(DelegationErrorCode::Internal, message)
    }

    pub(crate) fn not_found() -> Self {
        Self::new(DelegationErrorCode::NotFound, "Sub-agent not found")
    }
}

impl From<AppError> for DelegationError {
    fn from(_: AppError) -> Self {
        Self::internal("Store read failed")
    }
}

impl From<DelegationStoreError> for DelegationError {
    fn from(error: DelegationStoreError) -> Self {
        use DelegationErrorCode as Code;
        use DelegationStoreError as Refused;
        let mut message = error.to_string();
        let (code, details) = match error {
            Refused::ParentNotFound => (Code::ParentNotActive, None),
            Refused::NotFound => (Code::NotFound, None),
            Refused::CapDepth { limit } => (Code::CapDepth, Some(json!({ "limit": limit }))),
            Refused::CapActiveParent { limit, active } => (
                Code::CapActiveParent,
                Some(json!({ "limit": limit, "active": active })),
            ),
            Refused::CapActiveGlobal { limit, active } => (
                Code::CapActiveGlobal,
                Some(json!({ "limit": limit, "active": active })),
            ),
            Refused::CapLifetime { limit, total } => (
                Code::CapLifetime,
                Some(json!({ "limit": limit, "total": total })),
            ),
            Refused::WriterBusy => (Code::WriterBusy, None),
            Refused::WorktreeUnavailable => (Code::WorktreeUnavailable, None),
            Refused::RequestIdConflict => (Code::RequestIdConflict, None),
            Refused::CursorExpired { reset_cursor } => {
                message = "Read cursor expired.".into();
                let details = json!({ "resetCursor": reset_cursor });
                (Code::CursorExpired, Some(details))
            }
            Refused::InvalidInput(_) => (Code::InvalidArguments, None),
            Refused::Storage(_) => return Self::internal("Delegation store fault."),
        };
        Self {
            details,
            ..Self::new(code, message)
        }
    }
}

/// Reads one named option of a tool call, or says which value is wrong.
pub(crate) fn choice<T>(
    what: &str,
    raw: Option<&str>,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, DelegationError> {
    raw.map(|raw| parse(raw).ok_or_else(|| DelegationError::unknown(what, raw)))
        .transpose()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SpawnArgs {
    pub client_request_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub role: Option<String>,
    pub harness_id: Option<String>,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub access_mode: Option<String>,
    pub workspace_mode: Option<String>,
    pub wake: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitArgs {
    pub subthread_ids: Option<Vec<String>>,
    pub wait_for: Option<String>,
    pub until: Option<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadArgs {
    pub subthread_id: String,
    pub cursor: Option<String>,
    pub max_bytes: Option<usize>,
    pub include: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MessageArgs {
    pub client_request_id: Option<String>,
    pub subthread_id: String,
    pub prompt: String,
    pub delivery: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CancelArgs {
    pub client_request_id: Option<String>,
    pub subthread_id: String,
    pub cascade: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ListSubthreadsArgs {
    pub filter: Option<String>,
}

pub(crate) fn require(valid: bool, message: impl Into<String>) -> Result<(), DelegationError> {
    if valid {
        Ok(())
    } else {
        Err(DelegationError::invalid_arguments(message))
    }
}

pub(crate) fn validate_request(
    client_request_id: Option<&str>,
    title: Option<&str>,
    prompt: Option<&str>,
) -> Result<(), DelegationError> {
    let named = |id: &str| {
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    };
    require(
        client_request_id.is_none_or(named),
        "clientRequestId must match ^[A-Za-z0-9._:-]{1,128}$",
    )?;
    let titled = |title: &str| {
        (1..=120).contains(&title.trim().chars().count()) && !title.chars().any(char::is_control)
    };
    require(
        title.is_none_or(titled),
        "title must be 1..120 non-control characters",
    )?;
    require(
        prompt.is_none_or(|text| !text.trim().is_empty() && text.len() <= MAX_PROMPT_BYTES),
        format!("prompt must be 1..{MAX_PROMPT_BYTES} bytes"),
    )
}

pub(crate) fn allowed_child_access_modes(caller: SessionAccessMode) -> Vec<&'static str> {
    [
        SessionAccessMode::ReadOnly,
        SessionAccessMode::Plan,
        SessionAccessMode::Ask,
        SessionAccessMode::AcceptEdits,
        SessionAccessMode::WorkspaceWrite,
        SessionAccessMode::Auto,
    ]
    .into_iter()
    .filter(|mode| super::clamp_access_mode(caller, *mode) == *mode)
    .map(SessionAccessMode::as_str)
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadIdentityView {
    pub harness_id: Option<String>,
    pub brand: Option<HarnessBrand>,
    pub model_id: Option<String>,
    pub model_display_name: Option<String>,
    pub effort: Option<String>,
    pub identity_source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadDeliveryView {
    pub state: DeliveryState,
    pub notified_generation: i64,
    pub acknowledged_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadView {
    pub subthread_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub depth: i64,
    pub title: String,
    pub role: String,
    pub origin: &'static str,
    pub identity: SubthreadIdentityView,
    pub access_mode: String,
    pub workspace_mode: String,
    pub state: SubthreadState,
    pub state_reason: Option<String>,
    pub wait_reason: Option<WaitReason>,
    pub stalled: bool,
    pub turn_count: i64,
    pub changed_files_count: i64,
    pub last_progress_at: Option<i64>,
    pub settle_generation: i64,
    pub delivery: SubthreadDeliveryView,
    pub created_at: i64,
    pub updated_at: i64,
}

pub fn summary_to_view(
    summary: DelegatedSubthreadSummary,
    brand: Option<HarnessBrand>,
    model_display_name: Option<String>,
    stalled: bool,
) -> SubthreadView {
    SubthreadView {
        subthread_id: summary.child_chat_id,
        parent_chat_id: summary.parent_chat_id,
        root_chat_id: summary.root_chat_id,
        depth: summary.depth,
        title: summary.title,
        role: summary.role,
        origin: "sageRun",
        identity: SubthreadIdentityView {
            harness_id: summary.binding_id,
            brand,
            model_display_name: model_display_name
                .filter(|name| !name.trim().is_empty())
                .or_else(|| summary.model_id.clone()),
            model_id: summary.model_id,
            effort: summary.requested_effort,
            identity_source: match summary.identity_from_session {
                true => "session",
                false => "requested",
            },
        },
        access_mode: summary.access_mode,
        workspace_mode: summary.workspace_mode,
        state: summary.state,
        state_reason: summary.state_reason,
        wait_reason: summary.wait_reason,
        stalled,
        turn_count: summary.turn_count,
        changed_files_count: summary.changed_files_count,
        last_progress_at: summary.last_progress_at,
        settle_generation: summary.settle_generation,
        delivery: SubthreadDeliveryView {
            state: summary.delivery_state,
            notified_generation: summary.notified_generation,
            acknowledged_generation: summary.acked_generation,
        },
        created_at: summary.created_at,
        updated_at: summary.updated_at,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitResult {
    pub timed_out: bool,
    pub subthreads: Vec<SubthreadView>,
}

pub(crate) fn stamped(mut answer: Value) -> Value {
    if let Some(map) = answer.as_object_mut() {
        map.insert("ok".into(), json!(true));
        map.insert("protocol".into(), json!(AGENTS_PROTOCOL_VERSION));
    }
    answer
}

pub(crate) fn wrap_envelope(called: Result<Value, DelegationError>) -> Value {
    let is_error = called.is_err();
    let (text, structured) = match called {
        Ok(answer) => {
            let answer = stamped(answer);
            (answer.to_string(), answer)
        }
        Err(error) => (
            error.message.clone(),
            json!({ "ok": false, "protocol": AGENTS_PROTOCOL_VERSION, "error": error }),
        ),
    };
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": is_error
    })
}
