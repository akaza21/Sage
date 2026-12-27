//! Open-request queries, atomic `ResyncSnapshot` assembly, and remote Browser MCP reply/tab sync.

use std::sync::{Arc, PoisonError};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::AcpHostError;
use sage_acp_store::{AcpChatPage, ItemContent, OpenRequest};
use sage_browser::{BrowserFailure, valid_page_context_tab_id};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::rpc::{
    BrowserTabSyncEvent, HostBrowserFailure, HostBrowserResult, HostRpcError,
    RemoteBrowserTabState, RemoteChatPage, RemoteOpenRequest, ResyncSnapshot,
};
use url::Url;

use crate::local_engine::{LocalHostEngine, map_app_error};

const MAX_EXTERNAL_URL_BYTES: usize = 2048;

/// Validates an external URL elicitation (`http://` / `https://`, no userinfo, no control chars,
/// no backslashes/UNC, <= 2048 bytes).
pub fn validate_external_url(raw: &str) -> Result<String, AcpHostError> {
    let invalid = || AcpHostError::Failed("invalid external url".into());
    if raw.len() > MAX_EXTERNAL_URL_BYTES || raw.chars().any(char::is_control) || raw.contains('\\')
    {
        return Err(invalid());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid());
    }
    let parsed = Url::parse(trimmed).map_err(|_| invalid())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err(invalid());
    }
    Ok(parsed.to_string())
}

impl LocalHostEngine {
    pub fn open_requests(&self) -> AppResult<Arc<[OpenRequest]>> {
        let _loading = self.open_request_watch().begin_load();
        let requests = sage_acp_store::load_open_requests(self.database())
            .map_err(|err| AppError::InvalidRequest(format!("open requests: {err}")))?;
        let chat_ids = requests
            .iter()
            .map(|request| request.item.chat_id.as_str().to_owned())
            .collect();
        self.open_request_watch().finish_load(chat_ids);
        Ok(requests.into())
    }

    pub fn list_open_requests_wire(&self) -> Result<Vec<RemoteOpenRequest>, HostRpcError> {
        let now_ms = sage_core::time::now_millis();
        let open = self.open_requests().map_err(map_app_error)?;
        let mut out = Vec::with_capacity(open.len());
        for req in open.iter() {
            let remaining_ttl_ms = match &req.item.content {
                ItemContent::PermissionRequest {
                    user_input: Some(ui),
                    ..
                } => ui.auto_resolution_window_ms().map(|window| {
                    let elapsed =
                        u64::try_from((now_ms - req.item.created_at).max(0)).unwrap_or(u64::MAX);
                    window.saturating_sub(elapsed)
                }),
                _ => None,
            };
            let item_json =
                serde_json::to_value(&req.item).map_err(|err| HostRpcError::InvalidRequest {
                    message: err.to_string(),
                })?;
            out.push(RemoteOpenRequest {
                request_id: req.request_id.clone(),
                project_id: req.item.project_id.clone(),
                chat_id: req.item.chat_id.clone(),
                session_id: req.item.session_id.clone(),
                turn_id: req.item.turn_id.clone(),
                runtime_epoch: req.item.runtime_epoch,
                thread_chat_id: req.thread_chat_id.clone(),
                thread_title: req.thread_title.clone(),
                binding_id: req.binding_id.clone(),
                remaining_ttl_ms,
                item_json,
            });
        }
        Ok(out)
    }

    pub(crate) fn chat_page_on_wire(
        &self,
        page: &AcpChatPage,
    ) -> Result<RemoteChatPage, HostRpcError> {
        let (project_id, chat_id) = (page.project_id.as_str(), page.chat_id.as_str());
        let session = page.current_or_last_session();
        let access_mode = session.and_then(|session| {
            self.saved_access_mode(project_id, chat_id, session.binding_id.as_str())
        });
        Ok(RemoteChatPage {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            page_json: serde_json::to_value(page).map_err(|e| HostRpcError::InvalidRequest {
                message: e.to_string(),
            })?,
            access_mode,
        })
    }

    pub async fn build_resync_snapshot(
        &self,
        active_project_id: Option<String>,
        visible_chat_ids: Vec<String>,
    ) -> Result<ResyncSnapshot, HostRpcError> {
        let (event_log_id, event_seq) = (self.event_log_id(), self.event_seq());
        let bootstrap = self.bootstrap().map_err(map_app_error)?;
        let open_requests = self.list_open_requests_wire()?;
        let effective_project =
            active_project_id.or_else(|| bootstrap.project.as_ref().map(|p| p.id.clone()));
        let mut visible_pages = Vec::new();
        if let Some(pid) = effective_project.as_deref() {
            for cid in visible_chat_ids.into_iter().take(4) {
                if let Ok(page) = self.load_chat_page(pid, &cid)
                    && let Ok(page) = self.chat_page_on_wire(&page)
                {
                    visible_pages.push(page);
                }
            }
        }
        let harnesses = self.harness_definitions();
        let repo_state = effective_project.as_deref().and_then(|pid| {
            self.repo_state().watch_project(Some(pid));
            self.repo_state().snapshot(pid).map(|s| s.status.clone())
        });
        let active_browser_tabs = self.active_browser_tabs_snapshot();
        Ok(ResyncSnapshot {
            bootstrap,
            open_requests,
            visible_pages,
            harnesses,
            repo_state,
            active_browser_tabs,
            event_log_id,
            event_seq,
        })
    }

    pub(crate) fn complete_browser_mcp_reply(
        &self,
        client_id: &str,
        call_id: u64,
        outcome: Result<HostBrowserResult, HostBrowserFailure>,
        lease_sync: Option<RemoteBrowserTabState>,
    ) -> Result<(), HostRpcError> {
        let tx = {
            let mut calls = self
                .inner
                .remote_browser
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(pending) = calls.get(&call_id) else {
                return Err(HostRpcError::NotFound {
                    message: format!("unknown or expired browser call {call_id}"),
                });
            };
            if pending.owner_client_id != client_id {
                return Err(HostRpcError::PermissionDenied {
                    message: "non-owning client cannot reply to browser MCP command".into(),
                });
            }
            calls.remove(&call_id).expect("checked above").tx
        };
        if let Some(ref state) = lease_sync {
            if let Some(owner) = state.owner_client_id.as_deref()
                && owner != client_id
            {
                let _ = tx.send(Err(BrowserFailure::Denied));
                return Err(HostRpcError::PermissionDenied {
                    message: "lease_sync owner_client_id mismatch".into(),
                });
            }
            if validate_external_url(&state.url).is_err()
                || !valid_page_context_tab_id(&state.tab_label)
            {
                let _ = tx.send(Err(BrowserFailure::InvalidRequest));
                return Err(HostRpcError::InvalidRequest {
                    message: "invalid browser tab state".into(),
                });
            }
        }
        let mapped = match outcome {
            Ok(res) => Ok((res, lease_sync)),
            Err(err) => Err(from_wire_browser_failure(err)),
        };
        let _ = tx.send(mapped);
        Ok(())
    }

    pub(crate) fn apply_browser_tab_sync(
        &self,
        client_id: &str,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        event: BrowserTabSyncEvent,
    ) -> Result<(), HostRpcError> {
        match event {
            BrowserTabSyncEvent::Attach { mut state } => {
                if let Some(owner) = state.owner_client_id.as_deref()
                    && owner != client_id
                {
                    return Err(HostRpcError::PermissionDenied {
                        message: "cannot attach browser tab owned by another client".into(),
                    });
                }
                self.ensure_tab_owner(client_id, &state.tab_label)?;
                if !valid_page_context_tab_id(&state.tab_label)
                    || state.tab_label != format!("browser-{}", state.tab_id)
                {
                    return Err(HostRpcError::InvalidRequest {
                        message: "invalid browser tab label".into(),
                    });
                }
                state.url = validate_external_url(&state.url).map_err(|_| {
                    HostRpcError::InvalidRequest {
                        message: "invalid browser tab URL".into(),
                    }
                })?;
                state.owner_client_id = Some(client_id.to_owned());
                self.acp()
                    .sync_remote_browser_attach(
                        project_id,
                        chat_id,
                        &state.tab_label,
                        &state.url,
                        state.tab_revision,
                        state.user_control,
                    )
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: e.to_string(),
                    })?;
                self.inner.remote_browser.upsert_tab(state);
            }
            BrowserTabSyncEvent::Detach { tab_label, .. } => {
                self.ensure_tab_owner(client_id, &tab_label)?;
                self.acp()
                    .sync_remote_browser_detach(project_id, chat_id, &tab_label);
                self.remove_tracked_tab(&tab_label);
            }
            BrowserTabSyncEvent::TakeOver { tab_label } => {
                self.ensure_tab_owner(client_id, &tab_label)?;
                let _ = self.acp().sync_remote_browser_take_over(&tab_label);
                self.set_tracked_user_control(&tab_label, true);
            }
            BrowserTabSyncEvent::HandBack { tab_label } => {
                self.ensure_tab_owner(client_id, &tab_label)?;
                let _ = self.acp().sync_remote_browser_hand_back(&tab_label);
                self.set_tracked_user_control(&tab_label, false);
            }
            BrowserTabSyncEvent::Closed { tab_label } => {
                self.ensure_tab_owner(client_id, &tab_label)?;
                self.acp().sync_remote_browser_closed(&tab_label);
                self.remove_tracked_tab(&tab_label);
            }
            BrowserTabSyncEvent::Navigated {
                tab_id,
                url,
                tab_revision,
            } => {
                let label = format!("browser-{tab_id}");
                self.ensure_tab_owner(client_id, &label)?;
                let validated_url =
                    validate_external_url(&url).map_err(|_| HostRpcError::InvalidRequest {
                        message: "invalid navigated URL".into(),
                    })?;
                self.acp()
                    .sync_remote_browser_navigated(&label, &validated_url, tab_revision);
                let mut tabs = self
                    .inner
                    .remote_browser
                    .browser_tabs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(tab) = tabs.iter_mut().find(|t| {
                    &t.project_id == project_id && &t.chat_id == chat_id && t.tab_id == tab_id
                }) {
                    tab.url = validated_url;
                    tab.tab_revision = tab_revision;
                }
            }
        }
        self.inner
            .remote_browser
            .note_client_activity(client_id, Some((project_id.as_str(), chat_id.as_str())));
        Ok(())
    }

    fn ensure_tab_owner(&self, client_id: &str, tab_label: &str) -> Result<(), HostRpcError> {
        let tabs = self
            .inner
            .remote_browser
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(tab) = tabs.iter().find(|t| t.tab_label == tab_label)
            && tab
                .owner_client_id
                .as_deref()
                .is_some_and(|id| id != client_id)
        {
            return Err(HostRpcError::PermissionDenied {
                message: "non-owning client cannot mutate browser tab".into(),
            });
        }
        Ok(())
    }

    fn remove_tracked_tab(&self, tab_label: &str) {
        self.inner
            .remote_browser
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|t| t.tab_label != tab_label);
    }

    fn set_tracked_user_control(&self, tab_label: &str, user_control: bool) {
        let mut tabs = self
            .inner
            .remote_browser
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(tab) = tabs.iter_mut().find(|t| t.tab_label == tab_label) {
            tab.user_control = user_control;
        }
    }
}

pub(crate) fn from_wire_browser_failure(err: HostBrowserFailure) -> BrowserFailure {
    use HostBrowserFailure as W;
    use sage_browser::BrowserFailure as B;
    match err {
        W::InvalidRequest => B::InvalidRequest,
        W::Capacity => B::Capacity,
        W::StaleHandle => B::StaleHandle,
        W::Unavailable => B::Unavailable,
        W::OutcomeUnknown => B::OutcomeUnknown,
        W::Denied => B::Denied,
        W::NoAttachment => B::NoAttachment,
        W::UserControl => B::UserControl,
    }
}

pub(crate) fn from_wire_browser_result(
    wire: HostBrowserResult,
) -> Result<sage_browser::BrowserResult, BrowserFailure> {
    use sage_browser::{
        BrowserResult as B, ConsoleEntry, ElementHandle, NetworkEntry, SnapshotNode,
    };
    use sage_host_protocol::rpc::HostBrowserResultData as W;
    Ok(match wire.result {
        W::OpenTab { tab_id } => B::OpenTab { tab_id },
        W::Navigate {
            url,
            navigation_epoch,
        } => B::Navigate {
            url,
            navigation_epoch,
        },
        W::SnapshotPage {
            navigation_epoch,
            text,
            nodes,
        } => B::SnapshotPage {
            navigation_epoch,
            text,
            nodes: nodes
                .into_iter()
                .map(|n| SnapshotNode {
                    handle: ElementHandle::from_token(n.handle),
                    role: n.role,
                    name: n.name,
                })
                .collect(),
        },
        W::Act { applied } => B::Act { applied },
        W::WaitFor { matched } => B::WaitFor { matched },
        W::Screenshot {
            width,
            height,
            jpeg_base64,
        } => B::Screenshot {
            width,
            height,
            jpeg_base64,
        },
        W::ReadConsole {
            next_cursor,
            entries,
        } => B::ReadConsole {
            next_cursor,
            entries: entries
                .into_iter()
                .map(|e| ConsoleEntry {
                    cursor: e.cursor,
                    level: e.level,
                    text: e.text,
                })
                .collect(),
        },
        W::ReadNetwork {
            next_cursor,
            entries,
        } => B::ReadNetwork {
            next_cursor,
            entries: entries
                .into_iter()
                .map(|e| NetworkEntry {
                    cursor: e.cursor,
                    method: e.method,
                    url: e.url,
                    status: e.status,
                })
                .collect(),
        },
        W::Cdp { result } => B::Cdp { result },
    })
}
