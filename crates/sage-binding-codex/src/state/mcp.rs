use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::{OutgoingRequest, RequestError};
use sage_acp_core::{
    CodexMcpPage, MAX_LISTED_SERVERS, McpAuthUrl, McpInventory, MessageFields, NativeRpcReply,
};
use sage_acp_protocol::{contract::SafeText, intent::ExternalId, session_control::SessionControl};
use sage_core::text::truncate_utf8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpListAnswer {
    Awaited,
    RefreshAwaited,
    Abandoned,
}

fn is_read(kind: RequestKind) -> bool {
    matches!(kind, RequestKind::McpList | RequestKind::McpSignIn)
}

fn is_refresh(kind: RequestKind) -> bool {
    kind == RequestKind::McpListRefresh
}

fn mcp_list(
    id: u64,
    kind: RequestKind,
    thread: &ExternalId,
) -> Result<OutgoingRequest, RequestError> {
    let params = json!({"detail": "toolsAndAuthOnly", "limit": MAX_LISTED_SERVERS});
    OutgoingRequest::on_thread(id, kind, thread, params)
}

impl CodexAdapter {
    pub(crate) fn mcp_request(
        &mut self,
        id: u64,
        control: &SessionControl,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|_| true)?;
        let held = !matches!(control, SessionControl::ReloadMcpServers)
            && self.abandoned_too_many(is_read);
        if self.mcp_pending() || held {
            return Err(AdapterError::TurnIntentConflict);
        }
        let thread = self.thread()?;
        let request = match control {
            SessionControl::ReadMcpServers => mcp_list(id, RequestKind::McpList, &thread)?,
            SessionControl::ReloadMcpServers => {
                OutgoingRequest::build(id, RequestKind::McpReload, Value::Null)?
            }
            SessionControl::SignInMcpServer { name } => OutgoingRequest::on_thread(
                id,
                RequestKind::McpSignIn,
                &thread,
                json!({"name": name.as_str()}),
            )?,
            _ => return Err(AdapterError::ForeignRequest),
        };
        self.reserve(request)
    }

    pub(crate) fn mcp_pending(&self) -> bool {
        self.pending_id(|kind| is_read(kind) || kind == RequestKind::McpReload)
            .is_some()
    }

    pub(crate) fn abandon_mcp_read(&mut self) {
        self.abandon(is_read);
    }

    pub(super) fn mcp_list_awaited(&self) -> bool {
        self.abandoned(is_read) > 0 || self.awaits(RequestKind::McpList)
    }

    pub(crate) fn take_mcp_list_answer(&mut self, id: u64) -> Option<McpListAnswer> {
        if self.take_abandoned(id, |kind| is_read(kind) || is_refresh(kind)) {
            return Some(McpListAnswer::Abandoned);
        }
        let answer = match self.pending_kind(id)? {
            RequestKind::McpList => McpListAnswer::Awaited,
            RequestKind::McpListRefresh => McpListAnswer::RefreshAwaited,
            _ => return None,
        };
        self.take_pending(id);
        Some(answer)
    }

    pub(crate) fn queue_mcp_refresh(&mut self) {
        self.mcp_refresh_queued = true;
    }

    pub(crate) fn has_queued_mcp_refresh(&self) -> bool {
        self.mcp_refresh_queued
    }

    pub(crate) fn can_start_mcp_refresh(&self) -> bool {
        self.negotiated.is_some()
            && self.external_thread_id.is_some()
            && !self.awaits(RequestKind::McpListRefresh)
            && !self.abandoned_too_many(is_refresh)
    }

    pub(crate) fn start_mcp_refresh(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        if !self.can_start_mcp_refresh() {
            return Err(AdapterError::TurnIntentConflict);
        }
        let request = mcp_list(id, RequestKind::McpListRefresh, &self.thread()?)?;
        let request = self.reserve(request)?;
        self.mcp_refresh_queued = false;
        Ok(request)
    }

    pub(crate) fn complete_mcp_refresh(&mut self, updated: bool) {
        self.mcp_revision = self.mcp_revision.saturating_add(u64::from(updated));
    }

    pub(crate) fn abandon_mcp_refresh(&mut self) {
        self.abandon(is_refresh);
    }

    pub fn mcp_revision(&self) -> u64 {
        self.mcp_revision
    }

    pub(crate) fn complete_mcp(
        &mut self,
        id: u64,
        kind: RequestKind,
        response: &Map<String, Value>,
    ) -> NativeRpcReply {
        self.take_pending(id);
        if let Some(error) = response.get("error") {
            return refused(error.text("message"));
        }
        let result = response.get("result");
        let reply = match kind {
            RequestKind::McpList => result
                .and_then(|result| CodexMcpPage::deserialize(result).ok())
                .map(servers),
            RequestKind::McpSignIn => result
                .and_then(|result| McpAuthUrl::parse(result.text("authorizationUrl")?))
                .map(NativeRpcReply::McpSignIn),
            _ => Some(NativeRpcReply::Controlled(None)),
        };
        reply.unwrap_or(NativeRpcReply::Rejected)
    }
}

pub(crate) fn unbounded_mcp_list(frame: &[u8]) -> NativeRpcReply {
    #[derive(Deserialize)]
    struct Answer {
        result: Option<CodexMcpPage>,
        error: Option<AnswerError>,
    }
    #[derive(Deserialize)]
    struct AnswerError {
        message: Option<String>,
    }
    match serde_json::from_slice(frame) {
        Ok(Answer {
            error: Some(error), ..
        }) => refused(error.message.as_deref()),
        Ok(Answer {
            result: Some(page), ..
        }) => servers(page),
        _ => NativeRpcReply::TooLarge,
    }
}

fn servers(page: CodexMcpPage) -> NativeRpcReply {
    NativeRpcReply::McpServers(McpInventory::from_codex(page, sage_acp_core::available()))
}

fn refused(message: Option<&str>) -> NativeRpcReply {
    let reason = message.and_then(|message| {
        let mut line = message.replace(char::is_control, " ");
        truncate_utf8(&mut line, 512);
        SafeText::new("controlSummary", line.trim().to_owned()).ok()
    });
    NativeRpcReply::ControlRefused(reason)
}
