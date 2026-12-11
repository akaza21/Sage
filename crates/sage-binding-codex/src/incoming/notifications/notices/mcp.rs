use super::{
    CodexAdapter, ID_BYTES, IngressDisposition, IngressError, REAUTHENTICATION_REQUIRED,
    RequiredText, SessionNoticeLevel, SessionScopedEvent, clean, human, identity, notice,
    record_unprojected, single,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub(in super::super) fn mcp_oauth_completed(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some(_name) = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= ID_BYTES)
    else {
        record_unprojected("mcpServer/oauthLogin/completed");
        return Ok(IngressDisposition::IgnoredLate);
    };
    if params.get("success").and_then(Value::as_bool).is_none() {
        record_unprojected("mcpServer/oauthLogin/completed");
        return Ok(IngressDisposition::IgnoredLate);
    }
    if let Some(thread) = params.get("threadId").filter(|value| !value.is_null()) {
        let Some(thread) = thread
            .as_str()
            .filter(|t| !t.is_empty() && t.len() <= ID_BYTES)
        else {
            record_unprojected("mcpServer/oauthLogin/completed");
            return Ok(IngressDisposition::IgnoredLate);
        };
        let Some(bound) = adapter.bound_thread_id() else {
            return Ok(IngressDisposition::IgnoredLate);
        };
        if bound != thread {
            return Err(IngressError::Identity);
        }
    }
    Ok(IngressDisposition::Events(vec![
        crate::incoming::IncomingEvent::McpOauthCompleted,
    ]))
}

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
            Some(error) => format!("The MCP server {server} failed to start: {error}"),
            None => format!("The MCP server {server} failed to start."),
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
