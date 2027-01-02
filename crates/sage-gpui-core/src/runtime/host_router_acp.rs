//! `HostId`-scoped ACP chat pages, permissions, Browser MCP replies, and harnesses.

use std::sync::Arc;

use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageServerRequestId};
use sage_acp_service::{BrowserPermissionOwner, PermissionDecisionIntent};
use sage_acp_store::{AcpChatPage, OpenRequest, TurnPageCursor};
use sage_browser::BrowserPermissionChoice;
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    BrowserTabSyncEvent, HostBrowserFailure, HostBrowserResult, HostRequest, HostResponse,
    RemoteBrowserTabState, WireBrowserPermissionChoice, WirePermissionDecision,
};

use super::BackendRuntime;

fn decode_chat_page(runtime: &BackendRuntime, resp: HostResponse) -> AppResult<AcpChatPage> {
    match resp {
        HostResponse::ChatPage(page) => runtime
            .chat_page_from_wire(page)
            .map_err(|e| AppError::InvalidRequest(e.to_string())),
        _ => Err(AppError::InvalidRequest(
            "unexpected LoadChatPage response".into(),
        )),
    }
}

fn decode_open_requests(resp: HostResponse) -> AppResult<Arc<[OpenRequest]>> {
    match resp {
        HostResponse::OpenRequests(list) => {
            let mut out = Vec::with_capacity(list.len());
            for remote in list {
                let item = serde_json::from_value(remote.item_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                out.push(OpenRequest {
                    item,
                    request_id: remote.request_id,
                    thread_chat_id: remote.thread_chat_id,
                    thread_title: remote.thread_title,
                    binding_id: remote.binding_id,
                });
            }
            Ok(out.into())
        }
        _ => Err(AppError::InvalidRequest(
            "unexpected ListOpenRequests response".into(),
        )),
    }
}

fn wire_permission_decision(
    decision: sage_acp_protocol::permissions::PermissionDecision,
) -> WirePermissionDecision {
    match decision {
        sage_acp_protocol::permissions::PermissionDecision::Ask => WirePermissionDecision::Ask,
        sage_acp_protocol::permissions::PermissionDecision::AllowOnce => {
            WirePermissionDecision::AllowOnce
        }
        sage_acp_protocol::permissions::PermissionDecision::AllowAlways(scope) => {
            WirePermissionDecision::AllowAlways {
                scope_id: scope.as_ref().map(|s| s.as_str().to_owned()),
            }
        }
        sage_acp_protocol::permissions::PermissionDecision::Deny(reason) => {
            WirePermissionDecision::Deny {
                reason: reason.map(|r| r.as_str().to_owned()),
            }
        }
        sage_acp_protocol::permissions::PermissionDecision::Answer(answers) => {
            WirePermissionDecision::Answer { answers }
        }
    }
}

impl BackendRuntime {
    pub fn load_chat_page_with_cursor_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<AcpChatPage> {
        self.load_chat_page_measured_for_host(host_id, project_id, chat_id, cursor)
            .map(|measured| measured.page)
    }

    pub fn load_chat_page_measured_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<sage_acp_store::MeasuredChatPage> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .load_chat_page_measured_with_cursor(project_id, chat_id, cursor),
            HostId::Remote(_) => decode_chat_page(
                self,
                self.call_host_blocking(
                    host_id,
                    HostRequest::LoadChatPage {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                        cursor,
                    },
                )?,
            )
            .map(|page| sage_acp_store::MeasuredChatPage {
                page,
                sizes: sage_acp_store::PageSizeCache::default(),
            }),
        }
    }

    pub fn refresh_chat_page_measured_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        prev: Option<(&AcpChatPage, &sage_acp_store::PageSizeCache)>,
    ) -> AppResult<sage_acp_store::MeasuredChatPage> {
        match (host_id, prev) {
            (HostId::Local, Some((prev_page, prev_sizes))) if !prev_sizes.turn_bytes.is_empty() => {
                self.inner
                    .engine
                    .refresh_chat_page_measured(project_id, chat_id, prev_page, prev_sizes)
            }
            _ => self.load_chat_page_measured_for_host(host_id, project_id, chat_id, None),
        }
    }

    pub async fn load_chat_page_with_cursor_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<AcpChatPage> {
        self.load_chat_page_with_cursor_on_host_traced(host_id, project_id, chat_id, cursor, None)
            .await
    }

    pub async fn load_chat_page_with_cursor_on_host_traced(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
        action_id: Option<sage_core::perf_trace::ActionId>,
    ) -> AppResult<AcpChatPage> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .load_chat_page_with_cursor(project_id, chat_id, cursor),
            HostId::Remote(_) => decode_chat_page(
                self,
                self.call_host_with_action(
                    host_id,
                    HostRequest::LoadChatPage {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                        cursor,
                    },
                    action_id,
                )
                .await?,
            ),
        }
    }

    pub fn acknowledge_projection_bootstrap(&self, host_id: HostId) {
        if host_id.is_local() {
            self.inner.engine.acp().acknowledge_projection_bootstrap();
        }
    }

    pub fn set_shown_chats_for_host(&self, host_id: HostId, chat_ids: Vec<String>) {
        match host_id {
            HostId::Local => self.inner.engine.set_shown_chats(chat_ids),
            HostId::Remote(iid) => {
                if self.is_remote_host_connected(iid) {
                    let rt = self.clone();
                    self.tokio_handle().spawn(async move {
                        let _ = rt
                            .call_host(host_id, HostRequest::SetShownChats { chat_ids })
                            .await;
                    });
                }
            }
        }
    }

    pub fn open_requests_for_host(&self, host_id: HostId) -> AppResult<Arc<[OpenRequest]>> {
        match host_id {
            HostId::Local => self.inner.engine.open_requests(),
            HostId::Remote(_) => decode_open_requests(
                self.call_host_blocking(host_id, HostRequest::ListOpenRequests)?,
            ),
        }
    }

    pub async fn open_requests_on_host(&self, host_id: HostId) -> AppResult<Arc<[OpenRequest]>> {
        match host_id {
            HostId::Local => self.inner.engine.open_requests(),
            HostId::Remote(_) => decode_open_requests(
                self.call_host(host_id, HostRequest::ListOpenRequests)
                    .await?,
            ),
        }
    }

    pub fn resolve_permission_for_host(
        &self,
        host_id: HostId,
        intent: PermissionDecisionIntent,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.resolve_permission(intent),
            HostId::Remote(_) => self
                .call_host_blocking(
                    host_id,
                    HostRequest::ResolvePermission {
                        project_id: intent.owner.project_id,
                        chat_id: intent.owner.chat_id,
                        session_id: intent.owner.session_id,
                        turn_id: intent.turn_id,
                        runtime_epoch: intent.owner.runtime_epoch,
                        request_id: intent.request_id,
                        expected_revision: None,
                        decision: wire_permission_decision(intent.decision),
                    },
                )
                .map(|_| ()),
        }
    }

    pub async fn resolve_permission_on_host(
        &self,
        host_id: HostId,
        intent: PermissionDecisionIntent,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.resolve_permission(intent),
            HostId::Remote(_) => self
                .call_host(
                    host_id,
                    HostRequest::ResolvePermission {
                        project_id: intent.owner.project_id,
                        chat_id: intent.owner.chat_id,
                        session_id: intent.owner.session_id,
                        turn_id: intent.turn_id,
                        runtime_epoch: intent.owner.runtime_epoch,
                        request_id: intent.request_id,
                        expected_revision: None,
                        decision: wire_permission_decision(intent.decision),
                    },
                )
                .await
                .map(|_| ()),
        }
    }

    pub fn resolve_browser_permission_for_host(
        &self,
        host_id: HostId,
        owner: BrowserPermissionOwner,
        request_id: SageServerRequestId,
        choice: BrowserPermissionChoice,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .acp()
                .resolve_browser_permission_decision(owner, request_id, choice)
                .map(|_| ())
                .map_err(|e| AppError::InvalidRequest(format!("{e:?}"))),
            HostId::Remote(_) => {
                let wire_choice = match choice {
                    BrowserPermissionChoice::AllowOnce => WireBrowserPermissionChoice::AllowOnce,
                    BrowserPermissionChoice::AllowForOriginSession => {
                        WireBrowserPermissionChoice::AllowForOriginSession
                    }
                    BrowserPermissionChoice::AllowDeveloperMode => {
                        WireBrowserPermissionChoice::AllowDeveloperMode
                    }
                    BrowserPermissionChoice::Deny => WireBrowserPermissionChoice::Deny,
                };
                self.call_host_blocking(
                    host_id,
                    HostRequest::ResolveBrowserPermission {
                        project_id: owner.owner.project_id,
                        chat_id: owner.owner.chat_id,
                        session_id: owner.owner.session_id,
                        turn_id: owner.turn_id,
                        runtime_epoch: owner.owner.runtime_epoch,
                        request_id,
                        choice: wire_choice,
                    },
                )
                .map(|_| ())
            }
        }
    }

    pub async fn send_browser_mcp_reply(
        &self,
        host_id: HostId,
        call_id: u64,
        outcome: Result<HostBrowserResult, HostBrowserFailure>,
        lease_sync: Option<RemoteBrowserTabState>,
    ) -> AppResult<()> {
        self.call_host(
            host_id,
            HostRequest::BrowserMcpReply {
                call_id,
                outcome,
                lease_sync,
            },
        )
        .await
        .map(|_| ())
    }

    pub async fn send_browser_tab_sync(
        &self,
        host_id: HostId,
        project_id: SageProjectId,
        chat_id: SageChatId,
        event: BrowserTabSyncEvent,
    ) -> AppResult<()> {
        self.call_host(
            host_id,
            HostRequest::BrowserTabSync {
                project_id,
                chat_id,
                event,
            },
        )
        .await
        .map(|_| ())
    }

    pub fn refresh_harnesses_on_host(&self, host_id: HostId) {
        match host_id {
            HostId::Local => self.inner.engine.spawn_refresh_harnesses_and_caches(),
            HostId::Remote(_) => {
                let rt = self.clone();
                self.tokio_handle().spawn(async move {
                    if let Ok(HostResponse::Harnesses(_)) = rt
                        .call_host(host_id, HostRequest::DiscoverHarnesses { refresh: true })
                        .await
                    {
                        rt.emit_host_event(HostEventEnvelope {
                            host_id,
                            event: HostEvent::HarnessesUpdated,
                        });
                    }
                });
            }
        }
    }

    pub fn models_for_harness_on_host(
        &self,
        host_id: HostId,
        harness_id: &str,
    ) -> Vec<ModelOption> {
        match host_id {
            HostId::Local => self.inner.engine.models_for_harness(harness_id),
            HostId::Remote(_) => match self.call_host_blocking(
                host_id,
                HostRequest::ListModels {
                    harness_id: harness_id.to_owned(),
                },
            ) {
                Ok(HostResponse::Models(models)) => models,
                _ => Vec::new(),
            },
        }
    }

    pub async fn models_for_harness_async_on_host(
        &self,
        host_id: HostId,
        harness_id: &str,
    ) -> Vec<ModelOption> {
        match host_id {
            HostId::Local => self.inner.engine.models_for_harness(harness_id),
            HostId::Remote(_) => match self
                .call_host(
                    host_id,
                    HostRequest::ListModels {
                        harness_id: harness_id.to_owned(),
                    },
                )
                .await
            {
                Ok(HostResponse::Models(models)) => models,
                _ => Vec::new(),
            },
        }
    }

    pub fn probe_quota_for_host(&self, host_id: HostId) {
        match host_id {
            HostId::Local => self.inner.engine.spawn_quota_probe(),
            HostId::Remote(_) => {
                let rt = self.clone();
                self.tokio_handle().spawn(async move {
                    let _ = rt
                        .call_host(host_id, HostRequest::ProbeQuota { harness_id: None })
                        .await;
                });
            }
        }
    }
}
