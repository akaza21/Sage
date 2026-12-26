//! Multi-host `RuntimeEvent` / `HostEventEnvelope` routing so background events from
//! inactive hosts update their scoped `HostWorkspaceMap` without mutating the active host.

#[path = "host_events_map.rs"]
mod map;

use std::collections::HashSet;

use gpui::Context;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::event::{
    HostEvent, HostEventEnvelope, WireArtifactChange, WireArtifactsNotice,
};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::BrowserTabSyncEvent;

use self::map::{is_host_only_event, map_host_event_to_backend};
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
        let mut seen_proj: HashSet<(HostId, String, String)> = HashSet::new();
        for ev in events {
            match ev {
                RuntimeEvent::Host(envelope) => {
                    if envelope.host_id == self.active_host_id()
                        && matches!(
                            &envelope.event,
                            HostEvent::ArtifactsNotice(WireArtifactsNotice {
                                chat_id,
                                change: WireArtifactChange::Writing { .. },
                                ..
                            }) if self.active_chat_id.as_deref() != Some(chat_id.as_str())
                        )
                    {
                        continue;
                    }
                    if let HostEvent::ProjectionChanged {
                        ref project_id,
                        ref chat_id,
                    } = envelope.event
                        && !seen_proj.insert((
                            envelope.host_id,
                            project_id.clone(),
                            chat_id.clone(),
                        ))
                    {
                        continue;
                    }
                    redraw |= !matches!(envelope.event, HostEvent::OpenRequestsChanged);
                    self.apply_host_event_envelope(envelope, cx);
                }
                RuntimeEvent::Local(backend_ev) => {
                    if self.is_writing_in_hidden_chat(&backend_ev) {
                        continue;
                    }
                    if let BackendEvent::ProjectionChanged {
                        ref project_id,
                        ref chat_id,
                    } = backend_ev
                        && !seen_proj.insert((
                            self.active_host_id(),
                            project_id.clone(),
                            chat_id.clone(),
                        ))
                    {
                        continue;
                    }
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
            if matches!(event, HostEvent::Resync) {
                self.resync_single_host(host_id, cx);
                return;
            }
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
            HostEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => {
                let ws = self.hosts.workspaces.entry_mut(host_id);
                ws.thread_list.chat_changed(&chat_id);
                ws.dirty_chat_pages.insert(chat_id.clone());
                ws.rail_dirty = true;
                if let HostId::Remote(iid) = host_id {
                    self.refresh_background_remote_thread(iid, project_id, chat_id, cx);
                } else {
                    self.async_refresh.threads.all_changed();
                }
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
                chat_id,
                prompt,
                error,
            } => {
                self.pending_send_turns.remove(&chat_id);
                let name = self.host_display_name(&host_id);
                self.record_failed_send_draft(chat_id, prompt, format!("[{name}] {error}"));
            }
            HostEvent::SteerAccepted { chat_id, queue_id } => {
                self.remove_queued_prompt(&chat_id, queue_id, cx);
            }
            HostEvent::SteerFallback { chat_id, queue_id } => {
                if let Some(item) = self
                    .queued_prompts
                    .get_mut(&chat_id)
                    .and_then(|l| l.iter_mut().find(|q| q.id == queue_id))
                {
                    item.steering = false;
                }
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

    fn refresh_background_remote_thread(
        &mut self,
        iid: HostInstanceId,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let known_thread_id = self.hosts.cached_threads.get(&iid).and_then(|rows| {
            rows.iter()
                .find(|r| r.thread.thread_id == chat_id || r.chat_ids.iter().any(|c| c == &chat_id))
                .map(|r| r.thread.thread_id.clone())
        });
        let Some(thread_id) = known_thread_id else {
            self.spawn_remote_resync(iid, cx);
            return;
        };
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let Ok(members) = rt
                .load_thread_members_on_host(HostId::Remote(iid), &project_id, vec![thread_id])
                .await
            else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                if s.update_cached_remote_thread_members(iid, &members) {
                    s.async_refresh.threads.all_changed();
                    s.ensure_thread_list(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn refresh_background_local_snapshot(&self, cx: &mut Context<Self>) {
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
                    let changed = *entry.open_requests.list() != reqs;
                    entry.open_requests.replace_list(reqs);
                    if changed {
                        s.hosts.open_requests_revision =
                            s.hosts.open_requests_revision.wrapping_add(1);
                    }
                }
                entry.harnesses = loaded.2;
                s.async_refresh.threads.all_changed();
                s.ensure_thread_list(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_background_local_open_requests(&self, cx: &mut Context<Self>) {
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
                    let entry = s.hosts.workspaces.entry_mut(HostId::Local);
                    let changed = *entry.open_requests.list() != reqs;
                    entry.open_requests.replace_list(reqs);
                    if changed {
                        s.hosts.open_requests_revision =
                            s.hosts.open_requests_revision.wrapping_add(1);
                    }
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

    pub(super) fn resync_single_host(&mut self, host_id: HostId, cx: &mut Context<Self>) {
        self.runtime.acknowledge_projection_bootstrap(host_id);
        match host_id {
            HostId::Local => {
                if self.active_host_id() == HostId::Local {
                    self.reload_bootstrap();
                    self.refresh_open_requests(cx);
                    for cid in self.visible_chat_ids() {
                        self.drain_queued_prompt_if_idle(&cid, cx);
                    }
                } else {
                    self.refresh_background_local_snapshot(cx);
                }
            }
            HostId::Remote(iid) => {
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

    pub fn resync_all_connected_hosts(&mut self, cx: &mut Context<Self>) {
        self.resync_single_host(HostId::Local, cx);
        for iid in self.runtime.connected_remote_host_ids() {
            self.resync_single_host(HostId::Remote(iid), cx);
        }
    }
}
