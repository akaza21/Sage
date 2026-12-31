//! Multi-host `RuntimeEvent` / `HostEventEnvelope` routing so background events from
//! inactive hosts update their scoped `HostWorkspaceMap` without mutating the active host.

#[path = "host_events_map.rs"]
mod map;

use std::collections::HashSet;

use gpui::Context;
use sage_host_protocol::event::{
    HostEvent, HostEventEnvelope, WireArtifactChange, WireArtifactsNotice,
};
use sage_host_protocol::id::HostId;

use self::map::{is_host_only_event, map_host_event_to_backend};
use super::WorkbenchState;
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
                    let is_surface =
                        self.window_mode == sage_domain::chat::WorkbenchWindowMode::Surface;
                    redraw |= !matches!(
                        envelope.event,
                        HostEvent::OpenRequestsChanged | HostEvent::ProjectionChanged { .. }
                    ) || (is_surface
                        && matches!(envelope.event, HostEvent::ProjectionChanged { .. }));
                    self.apply_host_event_envelope(envelope, cx);
                }
                RuntimeEvent::ConnectionChanged => {
                    self.runtime.close_terminals_closed_while_away();
                    self.refresh_host_registry();
                    self.forget_connection_errors();
                    self.ensure_thread_list(cx);
                    if let HostId::Remote(iid) = self.active_host_id()
                        && self.runtime.is_remote_host_connected(iid)
                        && self.needs_resync_on_reconnect(iid)
                    {
                        self.spawn_remote_resync(iid, cx);
                    }
                    redraw = true;
                }
                RuntimeEvent::ConnectingStep => {
                    self.refresh_host_registry();
                    redraw = true;
                }
                RuntimeEvent::SignInQuestionsChanged => self.show_sign_in_question(cx),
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
                    if matches!(backend_ev, BackendEvent::Resync) {
                        self.show_sign_in_question(cx);
                    }
                    let is_surface =
                        self.window_mode == sage_domain::chat::WorkbenchWindowMode::Surface;
                    redraw |= !matches!(
                        backend_ev,
                        BackendEvent::OpenRequestsChanged | BackendEvent::ProjectionChanged { .. }
                    ) || (is_surface
                        && matches!(backend_ev, BackendEvent::ProjectionChanged { .. }));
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
            if host_id.is_remote()
                && let HostEvent::RepoStateChanged {
                    project_id: Some(ref pid),
                } = event
            {
                if self.active_repo_project().as_deref() == Some(pid.as_str()) {
                    self.runtime.fetch_remote_repo_state_cached(host_id, pid);
                }
                return;
            }
            if host_id.is_remote()
                && matches!(event, HostEvent::RepoStateChanged { project_id: None })
            {
                self.runtime.reread_pull_requests(host_id);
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
                ws.dirty_chat_pages.insert(chat_id.clone());
                ws.rail_dirty = true;
                self.settle_background_send(&project_id, &chat_id, cx);
                if let HostId::Remote(iid) = host_id {
                    self.refresh_background_remote_thread(iid, project_id, chat_id, cx);
                } else {
                    self.async_refresh.threads.chat_changed(&chat_id);
                    self.ensure_thread_list(cx);
                    self.schedule_background_host_rail_refresh(HostId::Local, cx);
                }
            }
            HostEvent::HarnessModelsReady { harness_id, models } => {
                self.keep_background_models(host_id, harness_id, models);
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
                if let Some(pending) = self.pending_send_turns.remove(&chat_id) {
                    self.remember_failed_send_intent(&chat_id, &prompt, pending.client_intent_id);
                }
                let name = self.host_display_name(&host_id);
                self.record_failed_send_draft(chat_id, prompt, format!("[{name}] {error}"));
            }
            HostEvent::SteerAccepted { .. } | HostEvent::SteerFallback { .. } => {
                if let Some(steered) = map_host_event_to_backend(event) {
                    self.apply_backend_event(steered, cx);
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
            HostEvent::HarnessRefreshFinished { error } if host_id.is_local() => {
                self.finish_harness_refresh(error, cx);
            }
            HostEvent::McpServersChanged if host_id.is_local() => {
                self.async_refresh.mcp_servers_rev += 1;
            }
            HostEvent::RepoStateChanged { project_id: None } => {}
            HostEvent::RepoStateChanged {
                project_id: Some(pid),
            } => match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => {
                    if let Some(snap) = self.runtime.repo_state_snapshot(HostId::Local, &pid) {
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

    pub(super) fn schedule_background_host_rail_refresh(
        &mut self,
        host_id: HostId,
        cx: &mut Context<Self>,
    ) {
        let min_interval = super::async_refresh::RAIL_REFRESH_MIN_INTERVAL;
        let slot = self
            .async_refresh
            .bg_rail_refresh
            .entry(host_id)
            .or_default();
        if slot.in_flight {
            slot.changed_during_read = true;
            return;
        }
        let elapsed = slot.last.map(|t| t.elapsed()).unwrap_or(min_interval);
        if elapsed >= min_interval {
            slot.task = None;
            self.run_background_host_rail_refresh(host_id, cx);
        } else if slot.task.is_none() {
            let wait = min_interval.saturating_sub(elapsed);
            slot.task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |s, cx| {
                    if let Some(slot) = s.async_refresh.bg_rail_refresh.get_mut(&host_id) {
                        slot.task = None;
                    }
                    if s.active_host_id() != host_id {
                        s.run_background_host_rail_refresh(host_id, cx);
                    }
                });
            }));
        }
    }

    fn run_background_host_rail_refresh(&mut self, host_id: HostId, cx: &mut Context<Self>) {
        let slot = self
            .async_refresh
            .bg_rail_refresh
            .entry(host_id)
            .or_default();
        if slot.in_flight {
            slot.changed_during_read = true;
            return;
        }
        slot.in_flight = true;
        let rt = self.runtime.clone();
        slot.task = Some(cx.spawn(async move |this, cx| {
            let notifies = matches!(
                rt.settings().notification_preference(),
                Ok(sage_workbench_store::NotificationPreference::BackgroundTurns)
            );
            let snap = if !notifies && host_id.is_local() {
                None
            } else if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move { rt.bootstrap().ok() })
                    .await
            } else {
                rt.bootstrap_on_host(host_id).await.ok()
            };
            let _ = this.update(cx, |s, cx| {
                let mut changed = false;
                if let Some(slot) = s.async_refresh.bg_rail_refresh.get_mut(&host_id) {
                    slot.in_flight = false;
                    slot.task = None;
                    slot.last = Some(std::time::Instant::now());
                    changed = std::mem::take(&mut slot.changed_during_read);
                }
                if s.active_host_id() == host_id {
                    return;
                }
                if let Some(snap) = snap {
                    if notifies {
                        s.notify_finished_turns_for_host(host_id, &snap, cx);
                    }
                    if let HostId::Remote(iid) = host_id {
                        s.cache_remote_bootstrap(iid, &snap);
                    }
                    let ws = s.hosts.workspaces.entry_mut(host_id);
                    ws.projects = snap.projects;
                    ws.unscoped_chats = snap.unscoped_chats;
                    ws.rail_dirty = true;
                } else {
                    s.hosts.workspaces.entry_mut(host_id).rail_dirty = true;
                }
                if host_id.is_remote() {
                    s.async_refresh.threads.host_changed(host_id);
                    s.ensure_thread_list(cx);
                }
                if changed {
                    s.schedule_background_host_rail_refresh(host_id, cx);
                }
                cx.notify();
            });
        }));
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
                s.async_refresh.threads.host_changed(HostId::Local);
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
                    s.async_refresh.threads.host_changed(HostId::Local);
                    s.ensure_thread_list(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
