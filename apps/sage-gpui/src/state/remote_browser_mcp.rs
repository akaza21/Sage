//! Host event handlers for `OpenExternalUrl`, `RemotePortsChanged`, `TerminalEnded`,
//! `BrowserMcpCommand`, `BrowserTabLifecycle`, `HostShuttingDown`, and `BrowserTabSync`.

#[path = "load_warnings.rs"]
mod load_warnings;

use std::collections::HashMap;

use super::{BrowserTabMetaPatch, RightPaneLens, WorkbenchState};
use crate::browser::BrowserPane;
use gpui::{Context, Entity, WeakEntity};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::event::{
    BrowserCommandOwner, BrowserTabLifecycleAction, HostBrowserCommand, HostBrowserRequest,
    HostBrowserScope, HostEvent,
};
use sage_host_protocol::id::HostId;
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{
    HostBrowserFailure, HostBrowserResult, HostBrowserResultData, RemoteBrowserTabState,
};

pub use super::host_switching::validate_desktop_external_url;

#[derive(Default)]
pub(crate) struct BrowserPaneRegistry(HashMap<u64, WeakEntity<BrowserPane>>);

impl BrowserPaneRegistry {
    pub(crate) fn register(&mut self, tab_id: u64, pane: WeakEntity<BrowserPane>) {
        self.0.retain(|_, w| w.upgrade().is_some());
        self.0.insert(tab_id, pane);
    }

    pub(crate) fn unregister(&mut self, tab_id: u64) {
        self.0.remove(&tab_id);
    }

    pub(super) fn get(&mut self, tab_id: u64) -> Option<Entity<BrowserPane>> {
        let ent = self.0.get(&tab_id).and_then(WeakEntity::upgrade);
        if ent.is_none() {
            self.0.remove(&tab_id);
        }
        ent
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteBrowserLease {
    pub host_id: HostId,
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub tab_revision: u64,
    pub user_control: bool,
    pub agent_opened: bool,
    pub owner_client_id: Option<String>,
    pub url: String,
}

impl RemoteBrowserLease {
    pub(super) fn to_wire(&self, tab_id: u64) -> RemoteBrowserTabState {
        RemoteBrowserTabState {
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            tab_id,
            tab_label: format!("browser-{tab_id}"),
            url: self.url.clone(),
            tab_revision: self.tab_revision,
            user_control: self.user_control,
            owner_client_id: self.owner_client_id.clone(),
        }
    }
}

impl WorkbenchState {
    pub(super) fn handle_host_only_event(
        &mut self,
        host_id: HostId,
        event: HostEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            HostEvent::OpenExternalUrl { url } => match validate_desktop_external_url(&url) {
                Ok(safe) => cx.open_url(&safe),
                Err(msg) => self.push_toast(msg, true),
            },
            HostEvent::RemotePortsChanged { ports } => {
                if let HostId::Remote(iid) = host_id {
                    self.hosts.dev_ports.insert(iid, ports);
                }
            }
            HostEvent::ComputerLoad {
                is_low_on_memory,
                is_overloaded,
            } => self.warn_of_load(host_id, is_low_on_memory, is_overloaded),
            HostEvent::TerminalEnded { .. } => {
                self.projection_revision = self.projection_revision.wrapping_add(1);
            }
            HostEvent::CloneProgress { clone_id, line } => {
                if let Some((toast, title)) = self.hosts.remote_clone_toasts.get(&clone_id).cloned()
                {
                    self.show_progress(toast, format!("{title}\n{line}"), cx);
                }
            }
            HostEvent::HostShuttingDown { reason } => {
                if let HostId::Remote(iid) = host_id {
                    self.hosts
                        .statuses
                        .insert(iid, HostConnectionState::Disconnected);
                    crate::browser::clear_remote_host_proxy_ports(iid);
                    let _ = self.runtime.disconnect_and_end_terminals(&iid.to_string());
                    if self.active_host_id() == host_id {
                        let name = self.host_display_name(&host_id);
                        self.push_toast(format!("{name} shut down: {reason}"), false);
                    }
                }
            }
            HostEvent::BrowserTabLifecycle { action } => {
                self.apply_remote_browser_tab_lifecycle(host_id, action, cx)
            }
            HostEvent::BrowserMcpCommand {
                call_id,
                owner,
                command,
            } => {
                self.handle_remote_browser_mcp_command(host_id, call_id, owner, command, cx);
            }
            _ => {}
        }
    }

    fn apply_remote_browser_tab_lifecycle(
        &mut self,
        host_id: HostId,
        action: BrowserTabLifecycleAction,
        cx: &mut Context<Self>,
    ) {
        let label = match &action {
            BrowserTabLifecycleAction::CloseTab { label }
            | BrowserTabLifecycleAction::CloseTabForShutdown { label }
            | BrowserTabLifecycleAction::QuarantineTab { label }
            | BrowserTabLifecycleAction::ClearHighlight { label } => label.as_str(),
            BrowserTabLifecycleAction::EmitAgentControl { tab } => tab.as_str(),
        };
        let Some(tab_id) = label
            .strip_prefix("browser-")
            .and_then(|s| s.parse::<u64>().ok())
        else {
            return;
        };
        let close = matches!(
            action,
            BrowserTabLifecycleAction::CloseTab { .. }
                | BrowserTabLifecycleAction::CloseTabForShutdown { .. }
                | BrowserTabLifecycleAction::QuarantineTab { .. }
        );
        if self.active_host_id() != host_id {
            if close {
                self.remote_browser_leases.remove(&tab_id);
                crate::browser::set_tab_host_context(tab_id, HostId::Local, false);
                self.hosts
                    .workspaces
                    .entry_mut(host_id)
                    .browser_tabs
                    .retain(|t| t.id != tab_id);
            }
            return;
        }
        match action {
            BrowserTabLifecycleAction::CloseTab { .. }
            | BrowserTabLifecycleAction::CloseTabForShutdown { .. }
            | BrowserTabLifecycleAction::QuarantineTab { .. } => {
                self.remote_browser_leases.remove(&tab_id);
                crate::browser::set_tab_host_context(tab_id, HostId::Local, false);
                self.mark_browser_tab_unloaded(tab_id, cx);
                self.close_right_pane_tab(RightPaneLens::Browser(tab_id), cx);
            }
            BrowserTabLifecycleAction::ClearHighlight { .. } => {
                if let Some(pane) = self.browser_panes.get(tab_id) {
                    pane.update(cx, |p, cx| p.apply_remote_highlight_clear(cx));
                }
            }
            BrowserTabLifecycleAction::EmitAgentControl { .. } => {
                crate::browser::set_tab_host_context(tab_id, host_id, true);
                if let Some(lease) = self.remote_browser_leases.get_mut(&tab_id) {
                    lease.user_control = false;
                }
                if let Some(pane) = self.browser_panes.get(tab_id) {
                    pane.update(cx, |p, cx| p.apply_remote_agent_control(true, cx));
                }
            }
        }
    }

    fn handle_remote_open_tab(
        &mut self,
        host_id: HostId,
        call_id: u64,
        owner: BrowserCommandOwner,
        session_id: String,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(safe_url) = validate_desktop_external_url(&url) else {
            return self.send_mcp_err(host_id, call_id, HostBrowserFailure::InvalidRequest);
        };
        let (pid, cid) = (owner.project_id.clone(), owner.chat_id.clone());
        let tab_id = (self.active_host_id() == host_id)
            .then(|| {
                self.open_new_browser_tab_for_chat(
                    Some(pid.as_str().to_owned()),
                    Some(cid.as_str().to_owned()),
                    None,
                    cx,
                )
            })
            .flatten();
        let Some(tab_id) = tab_id else {
            return self.send_mcp_err(host_id, call_id, HostBrowserFailure::Unavailable);
        };
        crate::browser::set_tab_host_context(tab_id, host_id, true);
        let lease = RemoteBrowserLease {
            host_id,
            project_id: pid,
            chat_id: cid,
            tab_revision: 1,
            user_control: false,
            agent_opened: true,
            owner_client_id: Some(owner.client_id),
            url: safe_url.clone(),
        };
        let lease_state = lease.to_wire(tab_id);
        self.remote_browser_leases.insert(tab_id, lease);
        let finish_open = move |s: &mut Self, cx: &mut Context<Self>| {
            let Some(meta) = s.browser_tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(HostBrowserFailure::NoAttachment);
            };
            meta.url = Some(safe_url.clone());
            s.pending_browser_navs.push((tab_id, safe_url));
            s.open_right_pane_lens(RightPaneLens::Browser(tab_id), cx);
            Ok(())
        };
        let rt = self.runtime.clone();
        if let HostId::Remote(iid) = host_id {
            cx.spawn(async move |this, cx| {
                if rt.open_browser_socks_proxy_for_host(iid).await.is_err() {
                    let _ = this.update(cx, |s, cx| {
                        s.remote_browser_leases.remove(&tab_id);
                        crate::browser::set_tab_host_context(tab_id, HostId::Local, false);
                        s.close_right_pane_tab(RightPaneLens::Browser(tab_id), cx);
                    });
                    let _ = rt
                        .send_browser_mcp_reply(
                            host_id,
                            call_id,
                            Err(HostBrowserFailure::Unavailable),
                            None,
                        )
                        .await;
                    return;
                }
                let ready = this
                    .update(cx, finish_open)
                    .unwrap_or(Err(HostBrowserFailure::Unavailable));
                let (outcome, lease_sync) = match ready {
                    Ok(()) => (
                        Ok(HostBrowserResult {
                            scope: HostBrowserScope { session_id, tab_id },
                            result: HostBrowserResultData::OpenTab { tab_id },
                        }),
                        Some(lease_state),
                    ),
                    Err(e) => (Err(e), None),
                };
                let _ = rt
                    .send_browser_mcp_reply(host_id, call_id, outcome, lease_sync)
                    .await;
            })
            .detach();
        } else {
            let _ = finish_open(self, cx);
            self.send_mcp_reply(
                host_id,
                call_id,
                Ok(HostBrowserResult {
                    scope: HostBrowserScope { session_id, tab_id },
                    result: HostBrowserResultData::OpenTab { tab_id },
                }),
                Some(lease_state),
            );
        }
    }

    fn handle_remote_browser_mcp_command(
        &mut self,
        host_id: HostId,
        call_id: u64,
        owner: BrowserCommandOwner,
        command: HostBrowserRequest,
        cx: &mut Context<Self>,
    ) {
        if owner.client_id != self.runtime.remote_client_id() {
            return;
        }
        let rt = self.runtime.clone();
        let scope = command.scope.clone();
        if let HostBrowserCommand::OpenTab { url } = command.command {
            return self.handle_remote_open_tab(host_id, call_id, owner, scope.session_id, url, cx);
        }
        let (pid, cid) = (owner.project_id.clone(), owner.chat_id.clone());
        if self.active_host_id() != host_id
            || !self.browser_tabs.iter().any(|t| t.id == scope.tab_id)
        {
            return self.send_mcp_err(host_id, call_id, HostBrowserFailure::NoAttachment);
        }
        if self
            .remote_browser_leases
            .get(&scope.tab_id)
            .is_some_and(|l| l.user_control)
        {
            return self.send_mcp_err(host_id, call_id, HostBrowserFailure::UserControl);
        }
        let cmd = match command.command {
            HostBrowserCommand::Navigate { url } => match validate_desktop_external_url(&url) {
                Ok(safe) => HostBrowserCommand::Navigate { url: safe },
                Err(_) => {
                    return self.send_mcp_err(host_id, call_id, HostBrowserFailure::InvalidRequest);
                }
            },
            other => other,
        };
        let Some(handle) = self
            .browser_panes
            .get(scope.tab_id)
            .and_then(|p| p.read(cx).live_cdp_handle())
        else {
            return self.send_mcp_err(host_id, call_id, HostBrowserFailure::Unavailable);
        };
        let b_scope = sage_browser::BrowserScope {
            session_id: scope.session_id.clone(),
            tab_id: scope.tab_id,
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::browser::execute_remote_browser_command(&handle, b_scope, cmd)
                })
                .await;
            let (outcome, lease_sync) = match res {
                Ok(data) => {
                    let lease_sync = if let HostBrowserResultData::Navigate { ref url, .. } = data {
                        this.update(cx, |s, cx| {
                            let lease =
                                s.remote_browser_leases
                                    .entry(scope.tab_id)
                                    .or_insert_with(|| RemoteBrowserLease {
                                        host_id,
                                        project_id: pid,
                                        chat_id: cid,
                                        tab_revision: 0,
                                        user_control: false,
                                        agent_opened: false,
                                        owner_client_id: Some(owner.client_id),
                                        url: String::new(),
                                    });
                            lease.tab_revision = lease.tab_revision.saturating_add(1);
                            lease.url = url.clone();
                            let wire = lease.to_wire(scope.tab_id);
                            s.apply_browser_tab_patch(
                                scope.tab_id,
                                BrowserTabMetaPatch {
                                    url: Some(url.clone()),
                                    ..Default::default()
                                },
                                cx,
                            );
                            wire
                        })
                        .ok()
                    } else {
                        None
                    };
                    (
                        Ok(HostBrowserResult {
                            scope,
                            result: data,
                        }),
                        lease_sync,
                    )
                }
                Err(fail) => (Err(fail), None),
            };
            let _ = rt
                .send_browser_mcp_reply(host_id, call_id, outcome, lease_sync)
                .await;
        })
        .detach();
    }

    fn send_mcp_err(&self, host_id: HostId, call_id: u64, err: HostBrowserFailure) {
        self.send_mcp_reply(host_id, call_id, Err(err), None);
    }

    fn send_mcp_reply(
        &self,
        host_id: HostId,
        call_id: u64,
        outcome: Result<HostBrowserResult, HostBrowserFailure>,
        lease_sync: Option<RemoteBrowserTabState>,
    ) {
        let rt = self.runtime.clone();
        rt.tokio_handle().spawn(async move {
            let _ = rt
                .send_browser_mcp_reply(host_id, call_id, outcome, lease_sync)
                .await;
        });
    }
}
