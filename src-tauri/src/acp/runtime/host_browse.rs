use std::collections::BTreeMap;

use serde_json::json;
use serde_json::{Map, Value};

pub(crate) const CURATED_APPLY_FILE_TOOL_NAME: &str = "sage.apply_file";
pub(crate) use crate::acp::core::host_browse::{
    CURATED_BROWSE_TOOL_NAME, admit_browse_url, admitted_browse_href_from_tool,
};
pub(crate) const MAX_HARNESS_BROWSE_SESSIONS: usize = 2;

const MAX_ID_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowseIntent {
    pub chat_id: String,
    pub session_id: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowseSession {
    pub chat_id: String,
    pub session_id: Option<String>,
    pub href: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostBrowseRequest {
    pub session_id: Option<String>,
    pub url: String,
}

#[derive(Debug, Default)]
pub(crate) struct BrowseHost {
    sessions: BTreeMap<String, BrowseSession>,
    next_revision: u64,
}

pub(crate) fn advertised_host_tools() -> &'static [&'static str] {
    &[CURATED_APPLY_FILE_TOOL_NAME, CURATED_BROWSE_TOOL_NAME]
}

pub(crate) fn is_advertised_host_tool(name: &str) -> bool {
    advertised_host_tools().contains(&name)
}

pub(crate) fn advertised_host_client_capabilities() -> Value {
    json!({
        "fs": { "readTextFile": true, "writeTextFile": false },
        "terminal": false,
        "_meta": { "sage": { "tools": advertised_host_tools() } }
    })
}

pub(crate) fn parse_host_browse_request(
    method: &str,
    params: Option<&Map<String, Value>>,
) -> Option<HostBrowseRequest> {
    if method != CURATED_BROWSE_TOOL_NAME {
        return None;
    }
    let params = params?;
    Some(HostBrowseRequest {
        session_id: params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        url: params
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    })
}

pub(crate) fn host_browse_session_matches(
    request: &HostBrowseRequest,
    active_session: &str,
) -> bool {
    request
        .session_id
        .as_deref()
        .is_none_or(|session| session == active_session)
}

impl BrowseHost {
    pub(crate) fn dispatch(&mut self, intent: &BrowseIntent) -> Option<BrowseSession> {
        if !is_safe_id(&intent.chat_id) {
            return None;
        }
        if intent
            .session_id
            .as_deref()
            .is_some_and(|session| !is_safe_id(session))
        {
            return None;
        }
        let href = admit_browse_url(&intent.url)?;
        if let Some(existing) = self.sessions.get(&intent.chat_id) {
            if sessions_conflict(existing.session_id.as_deref(), intent.session_id.as_deref()) {
                return None;
            }
            if existing.href == href {
                return Some(existing.clone());
            }
        }
        if !self.sessions.contains_key(&intent.chat_id)
            && self.sessions.len() >= MAX_HARNESS_BROWSE_SESSIONS
        {
            let oldest = self
                .sessions
                .iter()
                .min_by_key(|(_, session)| session.revision)
                .map(|(chat_id, _)| chat_id.clone());
            if let Some(oldest) = oldest {
                self.sessions.remove(&oldest);
            }
        }
        let revision = self.next_revision.max(1);
        self.next_revision = revision.saturating_add(1);
        let session = BrowseSession {
            chat_id: intent.chat_id.clone(),
            session_id: intent.session_id.clone(),
            href,
            revision,
        };
        self.sessions
            .insert(intent.chat_id.clone(), session.clone());
        Some(session)
    }

    pub(crate) fn session_for_chat(&self, chat_id: &str) -> Option<&BrowseSession> {
        self.sessions.get(chat_id)
    }
}

fn is_safe_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.contains('\0')
}

fn sessions_conflict(existing: Option<&str>, incoming: Option<&str>) -> bool {
    matches!((existing, incoming), (Some(left), Some(right)) if left != right)
}

mod tests;
