//! Multi-host `RuntimeEvent` / `HostEventEnvelope` routing so background events from
//! inactive hosts update their scoped `HostWorkspaceMap` without mutating the active host.

use gpui::Context;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::BrowserTabSyncEvent;

use super::WorkbenchState;
use super::remote_browser_mcp::{RemoteBrowserLease, validate_desktop_external_url};
use crate::runtime::{BackendEvent, RuntimeEvent};

impl WorkbenchState {
    pub fn handle_runtime_events(&mut self, events: Vec<RuntimeEvent>, cx: &mut Context<Self>) {
        self.flush_pending_chat_loads(cx);
        if events.is_empty() {
            return;
        }
        let mut redraw = false;
        for ev in events {
            match ev {
                RuntimeEvent::Host(envelope) => {
                    redraw |= !matches!(envelope.event, HostEvent::OpenRequestsChanged);
                    self.apply_host_event_envelope(envelope, cx);
                }
                RuntimeEvent::Local(backend_ev) => {
                    redraw |= !matches!(backend_ev, BackendEvent::OpenRequestsChanged);
                    self.apply_backend_event(backend_ev, cx);
                }
            }
        }
        if redraw {
            cx.notify();
        }
    }

    pub fn handle_host_event_envelope(
        &mut self,
        envelope: HostEventEnvelope,
        cx: &mut Context<Self>,
    ) {
        self.apply_host_event_envelope(envelope, cx);
        cx.notify();
    }

    fn apply_host_event_envelope(&mut self, envelope: HostEventEnvelope, cx: &mut Context<Self>) {
        let host_id = envelope.host_id;
        let event = envelope.event;
        if is_host_only_event(&event) {
            self.handle_host_only_event(host_id, event, cx);
            return;
        }
        if host_id == self.active_host_id() {
            if let Some(mapped) = map_host_event_to_backend(event) {
                self.apply_backend_event(mapped, cx);
            }
            return;
        }
        self.apply_background_host_event(host_id, event, cx);
    }

    fn apply_background_host_event(
        &mut self,
        host_id: HostId,
        event: HostEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            HostEvent::ProjectionChanged { .. } => {
                self.hosts
                    .workspaces
                    .entry_mut(host_id)
                    .thread_list
                    .all_changed();
                self.async_refresh.threads.all_changed();
                self.schedule_rail_refresh(cx);
            }
            HostEvent::HarnessModelsReady { harness_id, models } => {
                let entry = self.hosts.workspaces.entry_mut(host_id);
                entry
                    .harness_models_cache
                    .retain(|(id, _)| id != &harness_id);
                entry.harness_models_cache.push((harness_id, models));
            }
            HostEvent::Toast { message, is_error } => {
                let name = self.host_display_name(&host_id);
                self.push_toast(format!("[{name}] {message}"), is_error);
            }
            HostEvent::SendFailed {
                chat_id: _,
                prompt: _,
                error,
            } => {
                let name = self.host_display_name(&host_id);
                self.push_toast(format!("[{name}] Send failed: {error}"), true);
            }
            HostEvent::Resync => match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => self.refresh_background_local_snapshot(cx),
            },
            HostEvent::OpenRequestsChanged => match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => self.refresh_background_local_open_requests(cx),
            },
            HostEvent::HarnessesUpdated => match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => {
                    self.hosts.workspaces.entry_mut(HostId::Local).harnesses =
                        self.runtime.harness_definitions();
                }
            },
            HostEvent::RepoStateChanged { project_id } => match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => {
                    if let Some(pid) = project_id
                        && let Some(snap) = self.runtime.repo_state_snapshot(HostId::Local, &pid)
                    {
                        let entry = self.hosts.workspaces.entry_mut(HostId::Local);
                        if entry.active_project.as_ref().is_some_and(|p| p.id == pid) {
                            entry.repositories = snap.status.clone();
                        }
                    }
                }
            },
            _ => {}
        }
    }

    fn refresh_background_local_snapshot(&self, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    (
                        rt.bootstrap_for_host(HostId::Local),
                        rt.open_requests_for_host(HostId::Local),
                        rt.harness_definitions(),
                    )
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() == HostId::Local {
                    return;
                }
                let entry = s.hosts.workspaces.entry_mut(HostId::Local);
                if let Ok(snap) = loaded.0 {
                    entry.projects = snap.projects;
                    entry.unscoped_chats = snap.unscoped_chats;
                    entry.active_project = snap.project;
                    entry.bootstrap_loaded = true;
                    entry.bootstrap_error = None;
                }
                if let Ok(reqs) = loaded.1 {
                    entry.open_requests.replace_list(reqs);
                }
                entry.harnesses = loaded.2;
                s.async_refresh.threads.all_changed();
                s.ensure_thread_list(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_background_local_open_requests(&self, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { rt.open_requests_for_host(HostId::Local) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() == HostId::Local {
                    return;
                }
                if let Ok(reqs) = loaded {
                    s.hosts
                        .workspaces
                        .entry_mut(HostId::Local)
                        .open_requests
                        .replace_list(reqs);
                    s.async_refresh.threads.all_changed();
                    s.ensure_thread_list(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_desktop_browser_tab_attach(&mut self, tab_id: u64, raw_url: &str) {
        let host_id = self.active_host_id();
        if host_id.is_local() || self.remote_browser_leases.contains_key(&tab_id) {
            return;
        }
        let Ok(url) = validate_desktop_external_url(raw_url) else {
            return;
        };
        let Some((pid, cid)) = self
            .active_project
            .as_ref()
            .and_then(|p| SageProjectId::parse(&p.id).ok())
            .zip(
                self.active_chat_id
                    .as_deref()
                    .and_then(|c| SageChatId::parse(c).ok()),
            )
        else {
            return;
        };
        let lease = RemoteBrowserLease {
            host_id,
            project_id: pid.clone(),
            chat_id: cid.clone(),
            tab_revision: 1,
            user_control: false,
            agent_opened: false,
            owner_client_id: None,
            url,
        };
        let state = lease.to_wire(tab_id);
        self.remote_browser_leases.insert(tab_id, lease);
        self.emit_browser_tab_sync(host_id, pid, cid, BrowserTabSyncEvent::Attach { state });
    }

    pub(super) fn sync_desktop_browser_tab_navigated(&mut self, tab_id: u64, raw_url: &str) {
        let host_id = self.active_host_id();
        if host_id.is_local() {
            return;
        }
        let Ok(url) = validate_desktop_external_url(raw_url) else {
            return;
        };
        let Some(lease) = self.remote_browser_leases.get_mut(&tab_id) else {
            return self.sync_desktop_browser_tab_attach(tab_id, &url);
        };
        if lease.url == url {
            return;
        }
        lease.tab_revision = lease.tab_revision.saturating_add(1);
        lease.url = url.clone();
        let (l_host, pid, cid, rev) = (
            lease.host_id,
            lease.project_id.clone(),
            lease.chat_id.clone(),
            lease.tab_revision,
        );
        self.emit_browser_tab_sync(
            l_host,
            pid,
            cid,
            BrowserTabSyncEvent::Navigated {
                tab_id,
                url,
                tab_revision: rev,
            },
        );
    }

    pub(super) fn sync_desktop_browser_tab_closed(&mut self, tab_id: u64) {
        self.browser_panes.unregister(tab_id);
        let Some(lease) = self.remote_browser_leases.remove(&tab_id) else {
            return;
        };
        crate::browser::set_tab_host_context(tab_id, HostId::Local, false);
        let event = BrowserTabSyncEvent::Closed {
            tab_label: format!("browser-{tab_id}"),
        };
        self.emit_browser_tab_sync(lease.host_id, lease.project_id, lease.chat_id, event);
    }
}

fn is_host_only_event(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::OpenExternalUrl { .. }
            | HostEvent::RemotePortsChanged { .. }
            | HostEvent::TerminalEnded { .. }
            | HostEvent::BrowserMcpCommand { .. }
            | HostEvent::BrowserTabLifecycle { .. }
            | HostEvent::HostShuttingDown { .. }
    )
}

fn map_host_event_to_backend(event: HostEvent) -> Option<BackendEvent> {
    match event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
        } => Some(BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        }),
        HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
        } => Some(BackendEvent::ArtifactsChanged {
            project_id,
            chat_id,
        }),
        HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        } => Some(BackendEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        }),
        HostEvent::OpenRequestsChanged => Some(BackendEvent::OpenRequestsChanged),
        HostEvent::HarnessesUpdated => Some(BackendEvent::HarnessesUpdated),
        HostEvent::HarnessRefreshFinished { error } => {
            Some(BackendEvent::HarnessRefreshFinished { error })
        }
        HostEvent::HarnessModelsReady { harness_id, models } => {
            Some(BackendEvent::HarnessModelsReady { harness_id, models })
        }
        HostEvent::CommandsChanged => Some(BackendEvent::CommandsChanged),
        HostEvent::PinnedAppsChanged => Some(BackendEvent::PinnedAppsChanged),
        HostEvent::RepoStateChanged { project_id } => {
            Some(BackendEvent::RepoStateChanged { project_id })
        }
        HostEvent::QuotaUpdated(wire) => usage_from_wire(wire).map(BackendEvent::QuotaUpdated),
        HostEvent::QuotaProbeFinished { summary, error } => {
            Some(BackendEvent::QuotaProbeFinished {
                summary: summary.and_then(usage_from_wire),
                error,
            })
        }
        HostEvent::SteerAccepted { chat_id, queue_id } => {
            Some(BackendEvent::SteerAccepted { chat_id, queue_id })
        }
        HostEvent::SteerFallback { chat_id, queue_id } => {
            Some(BackendEvent::SteerFallback { chat_id, queue_id })
        }
        HostEvent::SendFailed {
            chat_id,
            prompt,
            error,
        } => Some(BackendEvent::SendFailed {
            chat_id,
            prompt,
            error,
        }),
        HostEvent::Toast { message, is_error } => Some(BackendEvent::Toast { message, is_error }),
        HostEvent::Resync => Some(BackendEvent::Resync),
        _ => None,
    }
}

fn usage_from_wire(
    wire: sage_host_protocol::event::ProviderUsageSummaryDto,
) -> Option<sage_acp_service::ProviderUsageSummaryDto> {
    let map_totals =
        |t: sage_host_protocol::event::SpendTotalsDto| sage_acp_service::SpendTotalsDto {
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cache_read_tokens: t.cache_read_tokens,
            cache_write_tokens: t.cache_write_tokens,
            total_tokens: t.total_tokens,
            cost_usd: t.cost_usd,
            turn_count: t.turn_count,
        };
    Some(sage_acp_service::ProviderUsageSummaryDto {
        quotas: wire
            .quotas
            .into_iter()
            .map(|q| sage_acp_service::HarnessQuotaDto {
                harness_id: q.harness_id,
                plan: q.plan,
                limit_reached: q.limit_reached,
                remaining_credits: q.remaining_credits,
                updated_at_ms: q.updated_at_ms,
                windows: q
                    .windows
                    .into_iter()
                    .map(|w| sage_acp_service::QuotaWindowDto {
                        label: w.label,
                        window_minutes: w.window_minutes,
                        used_percent: w.used_percent,
                        resets_at_ms: w.resets_at_ms,
                        updated_at_ms: w.updated_at_ms,
                    })
                    .collect(),
            })
            .collect(),
        providers: wire
            .providers
            .into_iter()
            .map(|p| sage_acp_service::ProviderSpendDto {
                provider_id: p.provider_id,
                label: p.label,
                harnesses: p.harnesses,
                day: map_totals(p.day),
                week: map_totals(p.week),
                daily_usd_cap: p.daily_usd_cap,
                weekly_usd_cap: p.weekly_usd_cap,
                last_recorded_at_ms: p.last_recorded_at_ms,
            })
            .collect(),
        updated_at_ms: wire.updated_at_ms,
    })
}
