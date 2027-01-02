//! Pure `HostEvent` -> `BackendEvent` mapping and wire quota DTO conversion.

use sage_db::provider_usage::{
    HarnessQuotaSummary, ProviderSpendSummary, ProviderUsageSummary, QuotaWindowSummary,
    SpendWindowTotals,
};
use sage_host_protocol::event::HostEvent;

use crate::runtime::{BackendEvent, wire_to_artifacts_notice};

pub(super) fn is_host_only_event(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::OpenExternalUrl { .. }
            | HostEvent::RemotePortsChanged { .. }
            | HostEvent::ComputerLoad { .. }
            | HostEvent::TerminalEnded { .. }
            | HostEvent::CloneProgress { .. }
            | HostEvent::BrowserMcpCommand { .. }
            | HostEvent::BrowserTabLifecycle { .. }
            | HostEvent::HostShuttingDown { .. }
    )
}

pub(super) fn map_host_event_to_backend(event: HostEvent) -> Option<BackendEvent> {
    match event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
            ..
        } => Some(BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        }),
        HostEvent::ChatStreamDelta(_) => None,
        HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
            artifact_id,
        } => Some(BackendEvent::ArtifactsChanged {
            project_id,
            chat_id,
            artifact_id,
        }),
        HostEvent::ArtifactsNotice(notice) => Some(BackendEvent::ArtifactsNotice(
            wire_to_artifacts_notice(notice),
        )),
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
        HostEvent::McpServersChanged => Some(BackendEvent::McpServersChanged),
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
        HostEvent::SessionImportProgress(progress) => {
            Some(BackendEvent::SessionImportProgress(progress))
        }
        HostEvent::HarnessInstallProgress(progress) => {
            Some(BackendEvent::HarnessInstallProgress(progress))
        }
        HostEvent::Resync => Some(BackendEvent::Resync),
        _ => None,
    }
}

fn usage_from_wire(
    wire: sage_host_protocol::event::ProviderUsageSummaryDto,
) -> Option<ProviderUsageSummary> {
    let map_totals = |t: sage_host_protocol::event::SpendTotalsDto| SpendWindowTotals {
        input_tokens: t.input_tokens,
        output_tokens: t.output_tokens,
        cache_read_tokens: t.cache_read_tokens,
        cache_write_tokens: t.cache_write_tokens,
        total_tokens: t.total_tokens,
        cost_usd: t.cost_usd,
        turn_count: t.turn_count,
    };
    Some(ProviderUsageSummary {
        quotas: wire
            .quotas
            .into_iter()
            .map(|q| HarnessQuotaSummary {
                harness_id: q.harness_id,
                plan: q.plan,
                limit_reached: q.limit_reached,
                remaining_credits: q.remaining_credits,
                updated_at_ms: q.updated_at_ms,
                windows: q
                    .windows
                    .into_iter()
                    .map(|w| QuotaWindowSummary {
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
            .map(|p| ProviderSpendSummary {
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

impl crate::state::WorkbenchState {
    pub(in crate::state) fn sync_desktop_browser_tab_attach(&mut self, tab_id: u64, raw_url: &str) {
        let host_id = self.active_host_id();
        if host_id.is_local() || self.remote_browser_leases.contains_key(&tab_id) {
            return;
        }
        let Ok(url) = crate::state::remote_browser_mcp::validate_desktop_external_url(raw_url)
        else {
            return;
        };
        let Some((pid, cid)) = self
            .active_project
            .as_ref()
            .and_then(|p| sage_acp_protocol::contract::SageProjectId::parse(&p.id).ok())
            .zip(
                self.active_chat_id
                    .as_deref()
                    .and_then(|c| sage_acp_protocol::contract::SageChatId::parse(c).ok()),
            )
        else {
            return;
        };
        let lease = crate::state::remote_browser_mcp::RemoteBrowserLease {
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
        self.emit_browser_tab_sync(
            host_id,
            pid,
            cid,
            sage_host_protocol::rpc::BrowserTabSyncEvent::Attach { state },
        );
    }

    pub(in crate::state) fn sync_desktop_browser_tab_navigated(
        &mut self,
        tab_id: u64,
        raw_url: &str,
    ) {
        let host_id = self.active_host_id();
        if host_id.is_local() {
            return;
        }
        let Ok(url) = crate::state::remote_browser_mcp::validate_desktop_external_url(raw_url)
        else {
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
            sage_host_protocol::rpc::BrowserTabSyncEvent::Navigated {
                tab_id,
                url,
                tab_revision: rev,
            },
        );
    }

    pub(in crate::state) fn sync_desktop_browser_tab_closed(&mut self, tab_id: u64) {
        self.browser_panes.unregister(tab_id);
        let Some(lease) = self.remote_browser_leases.remove(&tab_id) else {
            return;
        };
        crate::browser::set_tab_host_context(tab_id, sage_host_protocol::id::HostId::Local, false);
        let event = sage_host_protocol::rpc::BrowserTabSyncEvent::Closed {
            tab_label: format!("browser-{tab_id}"),
        };
        self.emit_browser_tab_sync(lease.host_id, lease.project_id, lease.chat_id, event);
    }

    pub(in crate::state) fn resync_single_host(
        &mut self,
        host_id: sage_host_protocol::id::HostId,
        cx: &mut gpui::Context<Self>,
    ) {
        self.runtime.acknowledge_projection_bootstrap(host_id);
        if self.active_host_id() == host_id {
            self.async_refresh.stream_delta_applied_rev.clear();
        }
        match host_id {
            sage_host_protocol::id::HostId::Local => {
                if self.active_host_id() == sage_host_protocol::id::HostId::Local {
                    self.reload_bootstrap();
                    self.refresh_open_requests(cx);
                    for cid in self.visible_chat_ids() {
                        self.drain_queued_prompt_if_idle(&cid, cx);
                    }
                } else {
                    self.refresh_background_local_snapshot(cx);
                }
            }
            sage_host_protocol::id::HostId::Remote(iid) => {
                self.spawn_remote_resync(iid, cx);
                if self.active_host_id() == host_id {
                    self.refresh_open_requests(cx);
                    for cid in self.visible_chat_ids() {
                        self.drain_queued_prompt_if_idle(&cid, cx);
                    }
                }
            }
        }
    }

    pub fn resync_all_connected_hosts(&mut self, cx: &mut gpui::Context<Self>) {
        self.resync_single_host(sage_host_protocol::id::HostId::Local, cx);
        for iid in self.runtime.connected_remote_host_ids() {
            self.resync_single_host(sage_host_protocol::id::HostId::Remote(iid), cx);
        }
    }

    pub(in crate::state) fn refresh_background_local_open_requests(
        &self,
        cx: &mut gpui::Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(
                    async move { rt.open_requests_for_host(sage_host_protocol::id::HostId::Local) },
                )
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() != sage_host_protocol::id::HostId::Local
                    && let Ok(reqs) = loaded
                {
                    s.apply_background_local_open_requests(reqs);
                    s.async_refresh
                        .threads
                        .host_changed(sage_host_protocol::id::HostId::Local);
                    s.ensure_thread_list(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn apply_background_local_open_requests(
        &mut self,
        reqs: std::sync::Arc<[sage_acp_store::OpenRequest]>,
    ) {
        let entry = self
            .hosts
            .workspaces
            .entry_mut(sage_host_protocol::id::HostId::Local);
        let changed = *entry.open_requests.list() != reqs;
        entry.open_requests.replace_list(reqs);
        if changed {
            self.hosts.open_requests_revision = self.hosts.open_requests_revision.wrapping_add(1);
        }
    }

    pub(in crate::state) fn refresh_background_local_snapshot(&self, cx: &mut gpui::Context<Self>) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    (
                        rt.bootstrap_for_host(sage_host_protocol::id::HostId::Local),
                        rt.open_requests_for_host(sage_host_protocol::id::HostId::Local),
                        rt.harness_definitions(),
                    )
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() == sage_host_protocol::id::HostId::Local {
                    return;
                }
                if let Ok(snap) = loaded.0 {
                    let entry = s
                        .hosts
                        .workspaces
                        .entry_mut(sage_host_protocol::id::HostId::Local);
                    entry.projects = snap.projects;
                    entry.unscoped_chats = snap.unscoped_chats;
                    entry.active_project = snap.project;
                    entry.bootstrap_loaded = true;
                    entry.bootstrap_error = None;
                }
                if let Ok(reqs) = loaded.1 {
                    s.apply_background_local_open_requests(reqs);
                }
                s.hosts
                    .workspaces
                    .entry_mut(sage_host_protocol::id::HostId::Local)
                    .harnesses = loaded.2;
                s.async_refresh
                    .threads
                    .host_changed(sage_host_protocol::id::HostId::Local);
                s.ensure_thread_list(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
