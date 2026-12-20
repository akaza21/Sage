use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::DelegatedSubthreadSummary;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub use super::wire_types::{
    AGENTS_PROTOCOL_VERSION, CallerInfo, CancelArgs, CancelResult, CapabilitiesResult,
    DelegationError, DelegationErrorCode, DelegationLimitsView, DeliveryReceipt,
    HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities, ListSubthreadsArgs,
    ListSubthreadsResult, MessageArgs, MessageResult, ReadArgs, ReadReceiptView, ReadResult,
    SPAWN_NEXT_GUIDANCE, SpawnArgs, SpawnResult, SubthreadDeliveryView, SubthreadIdentityView,
    SubthreadView, WaitArgs, WaitResult,
};
pub(crate) use super::wire_types::{
    EmptyArgs, MAX_CLIENT_REQUEST_ID_LEN, MAX_PROMPT_BYTES, MAX_TITLE_CHARS,
};

pub(crate) fn validate_client_request_id(raw: &str) -> Result<(), DelegationError> {
    let valid = !raw.is_empty()
        && raw.len() <= MAX_CLIENT_REQUEST_ID_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    if !valid {
        return Err(DelegationError::invalid_arguments(
            "clientRequestId must match ^[A-Za-z0-9._:-]{1,128}$",
        ));
    }
    Ok(())
}

pub(crate) fn validate_title(raw: &str) -> Result<(), DelegationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_TITLE_CHARS
        || raw.chars().any(char::is_control)
    {
        return Err(DelegationError::invalid_arguments(
            "title must be 1..120 non-control characters",
        ));
    }
    Ok(())
}

pub(crate) fn validate_prompt(raw: &str) -> Result<(), DelegationError> {
    if raw.trim().is_empty() || raw.len() > MAX_PROMPT_BYTES {
        return Err(DelegationError::invalid_arguments(format!(
            "prompt must be 1..{MAX_PROMPT_BYTES} bytes"
        )));
    }
    Ok(())
}

pub(crate) fn validate_role(raw: Option<&str>) -> Result<&'static str, DelegationError> {
    match raw.unwrap_or("general") {
        "implementation" => Ok("implementation"),
        "research" => Ok("research"),
        "review" => Ok("review"),
        "design" => Ok("design"),
        "test" => Ok("test"),
        "general" => Ok("general"),
        other => Err(DelegationError::invalid_arguments(format!(
            "Unsupported role '{other}'"
        ))),
    }
}

pub(crate) fn args_sha256<T: Serialize>(value: &T) -> [u8; 32] {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    Sha256::digest(&bytes).into()
}

pub fn allowed_child_access_modes(caller: SessionAccessMode) -> Vec<String> {
    let all = [
        SessionAccessMode::ReadOnly,
        SessionAccessMode::Plan,
        SessionAccessMode::Ask,
        SessionAccessMode::AcceptEdits,
        SessionAccessMode::WorkspaceWrite,
        SessionAccessMode::Auto,
    ];
    let ceiling = super::clamp_access_mode(caller, Some(SessionAccessMode::Auto));
    all.into_iter()
        .filter(|mode| super::clamp_access_mode(ceiling, Some(*mode)) == *mode)
        .map(|mode| super::access_mode_wire(mode).to_owned())
        .collect()
}

pub fn summary_to_view(
    summary: DelegatedSubthreadSummary,
    brand: Option<HarnessBrand>,
    model_display_name: Option<String>,
    stalled: bool,
) -> SubthreadView {
    let identity_source = if summary.identity_from_session {
        "session"
    } else {
        "requested"
    };
    let resolved_display = model_display_name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| summary.model_id.clone());
    SubthreadView {
        subthread_id: summary.child_chat_id,
        parent_chat_id: summary.parent_chat_id,
        root_chat_id: summary.root_chat_id,
        depth: summary.depth,
        title: summary.title,
        role: summary.role,
        origin: "sageRun".into(),
        identity: SubthreadIdentityView {
            harness_id: summary.binding_id,
            brand,
            model_id: summary.model_id,
            model_display_name: resolved_display,
            effort: summary.requested_effort,
            identity_source: identity_source.into(),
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

pub(crate) fn wrap_success_envelope(mut payload: Value) -> Value {
    if let Some(map) = payload.as_object_mut() {
        map.insert("ok".into(), json!(true));
        map.insert("protocol".into(), json!(AGENTS_PROTOCOL_VERSION));
    }
    let text = serde_json::to_string(&payload).unwrap_or_default();
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": payload,
        "isError": false
    })
}

pub(crate) fn wrap_error_envelope(error: &DelegationError) -> Value {
    let structured = json!({
        "ok": false,
        "protocol": AGENTS_PROTOCOL_VERSION,
        "error": error,
    });
    json!({
        "content": [{"type": "text", "text": error.message}],
        "structuredContent": structured,
        "isError": true
    })
}
