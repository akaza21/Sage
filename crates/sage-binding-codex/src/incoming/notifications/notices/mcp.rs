use super::{
    CodexAdapter, ID_BYTES, IngressDisposition, IngressError, REAUTHENTICATION_REQUIRED,
    RequiredText, SessionNoticeLevel, SessionScopedEvent, clean, human, notice, single,
    unprojected,
};
use sage_acp_core::MessageFields;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub(in super::super) fn mcp_oauth_completed(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let named = |key| {
        params
            .text(key)
            .filter(|value| !value.is_empty() && value.len() <= ID_BYTES)
    };
    if named("name").is_none() || params.flag("success").is_none() {
        return unprojected("mcpServer/oauthLogin/completed");
    }
    if params.get("threadId").is_some_and(|id| !id.is_null()) {
        let Some(thread) = named("threadId") else {
            return unprojected("mcpServer/oauthLogin/completed");
        };
        if adapter.bound_thread_id().is_none() {
            return Ok(IngressDisposition::IgnoredLate);
        }
        adapter.expect_thread(thread)?;
    }
    Ok(crate::incoming::IncomingEvent::McpOauthCompleted.into())
}

pub(in super::super) fn mcp_startup_failed(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    server: &str,
    thread: &str,
) -> Result<IngressDisposition, IngressError> {
    let problem_identity = format!("mcp-start:{:x}", Sha256::digest(server.as_bytes()));
    let server = clean(server, ID_BYTES);
    let message = if params.text("failureReason") == Some(REAUTHENTICATION_REQUIRED) {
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
        record.identity = Some(RequiredText::new("noticeIdentity", problem_identity)?);
    }
    if adapter.bound_thread_id().is_none() {
        adapter.buffer_session_notice(notice);
        return Ok(IngressDisposition::IgnoredLate);
    }
    single(adapter.thread_session_id(thread)?, notice)
}
