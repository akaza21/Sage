use super::{
    CodexAdapter, ID_BYTES, IngressDisposition, IngressError, REAUTHENTICATION_REQUIRED,
    RequiredText, SessionNoticeLevel, SessionScopedEvent, clean, human, identity, notice, single,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub(in super::super) fn mcp_oauth_completed(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= ID_BYTES)
        .ok_or(IngressError::Malformed)?;
    let _ = name;
    if params.get("success").and_then(Value::as_bool).is_none() {
        return Err(IngressError::Malformed);
    }
    if let Some(thread) = params.get("threadId").filter(|value| !value.is_null()) {
        let thread = thread
            .as_str()
            .filter(|t| !t.is_empty() && t.len() <= ID_BYTES)
            .ok_or(IngressError::Malformed)?;
        let Some(bound) = adapter.bound_thread_id() else {
            return Ok(IngressDisposition::IgnoredLate);
        };
        if bound != thread {
            return Err(IngressError::Identity);
        }
    }
    let error_limit = sage_core::limits::LIMITS.wire.frame_bytes as usize;
    for (field, limit) in [("loginId", ID_BYTES), ("error", error_limit)] {
        if let Some(value) = params.get(field).filter(|value| !value.is_null())
            && !value.as_str().is_some_and(|text| text.len() <= limit)
        {
            return Err(IngressError::Malformed);
        }
    }
    Ok(IngressDisposition::Events(vec![
        crate::acp::bindings::codex::incoming::IncomingEvent::McpOauthCompleted,
    ]))
}

/// Codex keeps running when an MCP server fails to start, so report the
/// missing tools without ending the session.
pub(in super::super) fn mcp_startup_failed(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    server: &str,
    thread: &str,
) -> Result<IngressDisposition, IngressError> {
    let problem_identity = format!("mcp-start:{:x}", Sha256::digest(server.as_bytes()));
    let server = clean(server, ID_BYTES);
    let message = if params.get("failureReason").and_then(Value::as_str)
        == Some(REAUTHENTICATION_REQUIRED)
    {
        format!(
            "The MCP server {server} needs you to sign in again; its tools are unavailable until then."
        )
    } else {
        match human(params, "error") {
            Ok(error) => format!("The MCP server {server} failed to start: {error}"),
            Err(_) => format!("The MCP server {server} failed to start."),
        }
    };
    let mut notice = notice(SessionNoticeLevel::Warning, "codex mcp", message)?;
    if let SessionScopedEvent::Notice(record) = &mut notice {
        record.diagnostic = true;
        record.identity = Some(
            RequiredText::new("noticeIdentity", problem_identity)
                .map_err(|_| IngressError::Content)?,
        );
    }
    if adapter.bound_thread_id().is_none() {
        adapter.buffer_session_notice(notice);
        return Ok(IngressDisposition::IgnoredLate);
    }
    single(adapter.thread_session_id(thread).map_err(identity)?, notice)
}
