use serde::Deserialize;
use serde_json::{Map, Value};

use super::{AdapterError, CodexAdapter, RequestKind};

/// Abandoned list reads whose late answers are still dropped; past these, a
/// new list waits for Codex to answer one of them.
const MAX_ABANDONED_LISTS: usize = 4;
use crate::acp::{
    bindings::codex::request::OutgoingRequest,
    goal::NativeRpcReply,
    mcp::inventory::{CodexMcpPage, McpAuthUrl, McpInventory},
};
use sage_acp_protocol::{contract::SafeText, session_control::SessionControl};

impl CodexAdapter {
    pub(crate) fn mcp_request(
        &mut self,
        id: u64,
        control: &SessionControl,
    ) -> Result<OutgoingRequest, AdapterError> {
        if self.negotiated.is_none() {
            return Err(AdapterError::CapabilityUnavailable);
        }
        // A list Codex is slow to answer holds back only further lists, and
        // only once several are outstanding.
        let lists_held = matches!(control, SessionControl::ReadMcpServers)
            && self.mcp.read_tombstones.len() >= MAX_ABANDONED_LISTS;
        if self.mcp_pending() || lists_held {
            return Err(AdapterError::TurnIntentConflict);
        }
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        let request = match control {
            SessionControl::ReadMcpServers => OutgoingRequest::mcp_list(id, &thread)?,
            SessionControl::ReloadMcpServers => OutgoingRequest::mcp_reload(id)?,
            SessionControl::SignInMcpServer { name } => {
                OutgoingRequest::mcp_sign_in(id, &thread, name.as_str())?
            }
            _ => return Err(AdapterError::ForeignRequest),
        };
        self.reserve(request)
    }

    pub(crate) fn mcp_pending(&self) -> bool {
        self.pending.iter().any(|(_, kind)| is_mcp(*kind))
    }

    pub(crate) fn abandon_mcp_read(&mut self) {
        let read = self
            .pending
            .iter()
            .find(|(_, kind)| *kind == RequestKind::McpList)
            .map(|(id, _)| *id);
        if let Some(id) = read {
            self.take_pending(id);
            self.mcp.read_tombstones.push(id);
        }
    }

    /// An MCP list answer can exceed the frame and structural bounds
    /// because Codex includes every tool's schema.
    pub(super) fn mcp_list_awaited(&self) -> bool {
        !self.mcp.read_tombstones.is_empty() || self.awaits(RequestKind::McpList)
    }

    pub(crate) fn take_mcp_list_answer(&mut self, id: u64) -> Option<McpListAnswer> {
        if self.take_mcp_tombstone(id) {
            return Some(McpListAnswer::Abandoned);
        }
        if self.take_mcp_refresh_tombstone(id) {
            return Some(McpListAnswer::RefreshAbandoned);
        }
        match self.pending_kind(id) {
            Some(RequestKind::McpList) => {
                self.take_pending(id);
                Some(McpListAnswer::Awaited)
            }
            Some(RequestKind::McpListRefresh) => {
                self.take_pending(id);
                Some(McpListAnswer::RefreshAwaited)
            }
            _ => None,
        }
    }

    pub(crate) fn queue_mcp_refresh(&mut self) {
        self.mcp.refresh_queued = true;
    }

    pub(crate) fn has_queued_mcp_refresh(&self) -> bool {
        self.mcp.refresh_queued
    }

    pub(crate) fn can_start_mcp_refresh(&self) -> bool {
        self.negotiated.is_some()
            && self.external_thread_id.is_some()
            && !self.awaits(RequestKind::McpListRefresh)
            && self.mcp.refresh_tombstones.len() < MAX_ABANDONED_LISTS
    }

    pub(crate) fn start_mcp_refresh(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        if !self.can_start_mcp_refresh() {
            return Err(AdapterError::TurnIntentConflict);
        }
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        let request = OutgoingRequest::mcp_list_refresh(id, &thread)?;
        let reserved = self.reserve(request)?;
        self.mcp.refresh_queued = false;
        Ok(reserved)
    }

    pub(crate) fn complete_mcp_refresh(&mut self, updated: bool) {
        if updated {
            self.mcp.revision = self.mcp.revision.saturating_add(1);
        }
    }

    pub(crate) fn abandon_mcp_refresh(&mut self, id: u64) {
        if self.pending_kind(id) == Some(RequestKind::McpListRefresh) {
            self.take_pending(id);
            if self.mcp.refresh_tombstones.len() < MAX_ABANDONED_LISTS {
                self.mcp.refresh_tombstones.push(id);
            }
        }
    }

    pub(crate) fn mcp_revision(&self) -> u64 {
        self.mcp.revision
    }

    /// A list answer past the frame bound: `true` when it was the awaited
    /// list, which is then over. An abandoned one is simply dropped.
    pub(crate) fn mcp_list_oversized(&mut self, id: u64) -> bool {
        self.take_mcp_list_answer(id) == Some(McpListAnswer::Awaited)
    }

    pub(crate) fn take_mcp_tombstone(&mut self, id: u64) -> bool {
        let before = self.mcp.read_tombstones.len();
        self.mcp.read_tombstones.retain(|dead| *dead != id);
        self.mcp.read_tombstones.len() != before
    }

    pub(crate) fn take_mcp_refresh_tombstone(&mut self, id: u64) -> bool {
        let before = self.mcp.refresh_tombstones.len();
        self.mcp.refresh_tombstones.retain(|dead| *dead != id);
        self.mcp.refresh_tombstones.len() != before
    }

    pub(crate) fn finish_mcp_refresh(
        &mut self,
        id: u64,
        response: &Map<String, Value>,
    ) -> super::super::incoming::IncomingEvent {
        self.take_pending(id);
        if response.get("error").is_some() {
            return super::super::incoming::IncomingEvent::McpListRefreshed { updated: false };
        }
        let updated = response
            .get("result")
            .is_some_and(|result| CodexMcpPage::deserialize(result).is_ok());
        super::super::incoming::IncomingEvent::McpListRefreshed { updated }
    }

    pub(crate) fn complete_mcp(
        &mut self,
        id: u64,
        kind: RequestKind,
        response: &Map<String, Value>,
    ) -> NativeRpcReply {
        let removed = self.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
        if let Some(error) = response.get("error") {
            return NativeRpcReply::ControlRefused(
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .and_then(reason),
            );
        }
        let result = response.get("result");
        match kind {
            RequestKind::McpList => result
                .and_then(|result| CodexMcpPage::deserialize(result).ok())
                .map_or(NativeRpcReply::Rejected, |page| {
                    NativeRpcReply::McpServers(McpInventory::from_codex(
                        page,
                        crate::system_browser::available(),
                    ))
                }),
            RequestKind::McpSignIn => result
                .and_then(|result| result.get("authorizationUrl"))
                .and_then(Value::as_str)
                .and_then(McpAuthUrl::parse)
                .map_or(NativeRpcReply::Rejected, NativeRpcReply::McpSignIn),
            _ => NativeRpcReply::Controlled(None),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct McpTracking {
    read_tombstones: Vec<u64>,
    refresh_tombstones: Vec<u64>,
    refresh_queued: bool,
    revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpListAnswer {
    Awaited,
    RefreshAwaited,
    Abandoned,
    RefreshAbandoned,
}

/// The awaited list's answer past the structural bounds the rest of the
/// wire keeps, read again without its tools' schemas.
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
    match serde_json::from_slice::<Answer>(frame) {
        Ok(Answer {
            error: Some(error), ..
        }) => NativeRpcReply::ControlRefused(error.message.as_deref().and_then(reason)),
        Ok(Answer {
            result: Some(page), ..
        }) => NativeRpcReply::McpServers(McpInventory::from_codex(
            page,
            crate::system_browser::available(),
        )),
        _ => NativeRpcReply::TooLarge,
    }
}

fn is_mcp(kind: RequestKind) -> bool {
    matches!(
        kind,
        RequestKind::McpList | RequestKind::McpReload | RequestKind::McpSignIn
    )
}

fn reason(message: &str) -> Option<SafeText<512>> {
    let mut line: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut end = line.len().min(512);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.truncate(end);
    SafeText::new("controlSummary", line.trim().to_owned()).ok()
}
