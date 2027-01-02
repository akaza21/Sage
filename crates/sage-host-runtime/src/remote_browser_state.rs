//! Remote browser client/tab ownership state and in-flight MCP call routing.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, PoisonError};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::BrowserTabQueryError;
use sage_browser::BrowserFailure;
use sage_host_protocol::rpc::{HostBrowserResult, RemoteBrowserTabState};
use tokio::sync::oneshot;

const MAX_TURN_CLIENT_OWNERS: usize = 256;

pub(crate) type BrowserReplyOutcome =
    Result<(HostBrowserResult, Option<RemoteBrowserTabState>), BrowserFailure>;

pub(crate) struct PendingBrowserCall {
    pub(crate) owner_client_id: String,
    pub(crate) tx: oneshot::Sender<BrowserReplyOutcome>,
}

#[derive(Default)]
pub(crate) struct RemoteBrowserState {
    pub(crate) active_clients: Mutex<HashSet<String>>,
    pub(crate) last_active_client: Mutex<Option<String>>,
    pub(crate) turn_client_owners: Mutex<HashMap<(String, String), String>>,
    pub(crate) browser_tabs: Mutex<Vec<RemoteBrowserTabState>>,
    pub(crate) in_flight: Mutex<HashMap<u64, PendingBrowserCall>>,
    pub(crate) next_call_id: AtomicU64,
}

impl RemoteBrowserState {
    pub(crate) fn connect_client(&self, client_id: &str) {
        self.active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(client_id.to_owned());
        *self
            .last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(client_id.to_owned());
    }

    pub(crate) fn disconnect_client(&self, client_id: &str) -> bool {
        let is_empty = {
            let mut active = self
                .active_clients
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            active.remove(client_id);
            let mut last = self
                .last_active_client
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if last.as_deref() == Some(client_id) {
                *last = active.iter().next().cloned();
            }
            active.is_empty()
        };
        let orphaned: Vec<_> = {
            let mut calls = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let ids: Vec<u64> = calls
                .iter()
                .filter_map(|(&id, call)| (call.owner_client_id == client_id).then_some(id))
                .collect();
            ids.into_iter().filter_map(|id| calls.remove(&id)).collect()
        };
        for call in orphaned {
            let _ = call.tx.send(Err(BrowserFailure::OutcomeUnknown));
        }
        is_empty
    }

    pub(crate) fn note_client_activity(&self, client_id: &str, chat: Option<(&str, &str)>) {
        if !self
            .active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(client_id)
        {
            return;
        }
        *self
            .last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(client_id.to_owned());
        if let Some((project_id, chat_id)) = chat {
            let mut owners = self
                .turn_client_owners
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if owners.len() >= MAX_TURN_CLIENT_OWNERS {
                owners.clear();
            }
            owners.insert(
                (project_id.to_owned(), chat_id.to_owned()),
                client_id.to_owned(),
            );
        }
    }

    pub(crate) fn resolve_owner_client(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        tab_id: u64,
    ) -> Result<String, BrowserFailure> {
        let active = self
            .active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if tab_id != 0 {
            let tabs = self
                .browser_tabs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(cid) = tabs.iter().find_map(|t| {
                (&t.project_id == project_id && &t.chat_id == chat_id && t.tab_id == tab_id)
                    .then_some(t.owner_client_id.as_deref())
                    .flatten()
            }) {
                return active
                    .contains(cid)
                    .then(|| cid.to_owned())
                    .ok_or(BrowserFailure::Unavailable);
            }
        }
        if let Some(cid) = self
            .turn_client_owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project_id.as_str().to_owned(), chat_id.as_str().to_owned()))
            .cloned()
        {
            return active
                .contains(&cid)
                .then_some(cid)
                .ok_or(BrowserFailure::Unavailable);
        }
        self.last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|cid| active.contains(cid.as_str()))
            .cloned()
            .ok_or(BrowserFailure::Unavailable)
    }

    pub(crate) fn settled_tab(&self, label: &str) -> Result<(String, u64), BrowserTabQueryError> {
        self.browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|t| t.tab_label == label)
            .map(|t| (t.url.clone(), t.tab_revision))
            .ok_or(BrowserTabQueryError::TabUnavailable)
    }

    pub(crate) fn upsert_tab(&self, state: RemoteBrowserTabState) {
        let mut tabs = self
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = tabs.iter_mut().find(|t| t.tab_label == state.tab_label) {
            *existing = state;
        } else {
            tabs.push(state);
        }
    }

    pub(crate) fn active_tabs_snapshot(&self) -> Vec<RemoteBrowserTabState> {
        self.browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn clear_all(&self) {
        let drained: Vec<_> = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, call)| call)
            .collect();
        for call in drained {
            let _ = call.tx.send(Err(BrowserFailure::OutcomeUnknown));
        }
    }
}
