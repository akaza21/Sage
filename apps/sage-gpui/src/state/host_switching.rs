//! `HostId` workspace switching, remote resync application, and auto-connect startup.

mod connecting;
#[path = "host_switching_tabs.rs"]
mod tabs;
mod teardown;

pub use self::tabs::validate_desktop_external_url;

use std::collections::{HashMap, HashSet};

use gpui::Context;
use sage_acp_store::OpenRequest;
use sage_domain::project::BootstrapSnapshot;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{RemoteBrowserTabState, ResyncSnapshot};
use sage_host_runtime::edited_files::EarlierWork;

use super::remote_browser_mcp::RemoteBrowserLease;
use super::threads::thread_rows;
use super::{RightPaneLens, WorkbenchState};
use crate::runtime::read_error;

impl WorkbenchState {
    pub fn switch_host(&mut self, target: HostId, cx: &mut Context<Self>) {
        self.hosts.chosen_when_ready = None;
        self.refresh_host_registry();
        if self.hosts.active_host_id == target {
            if let HostId::Remote(iid) = target
                && !self.runtime.is_remote_host_connected(iid)
            {
                self.connect_and_sync_remote_host(iid, cx);
            }
            cx.notify();
            return;
        }
        let outgoing_id = self.hosts.active_host_id;
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        if let Some(outgoing_chat_id) = self.active_chat_id.clone() {
            self.save_right_pane_tabs(outgoing_chat_id);
        }
        self.flush_editor_tabs();
        self.cancel_editor_tabs_save_task();
        if let HostId::Remote(iid) = outgoing_id {
            self.keep_listed_remote_threads(iid);
        }
        let mut outgoing_snap = self.take_active_host_workspace();
        if outgoing_id == HostId::Local && self.runtime.has_project_switch_in_flight() {
            outgoing_snap.rail_dirty = true;
        }
        self.hosts.workspaces.insert(outgoing_id, outgoing_snap);

        self.hosts.active_host_id = target;
        self.hosts.cached_threads.set_active_host(target);
        if let HostId::Remote(iid) = target
            && self.hosts.cached_threads.is_evicted(&iid)
        {
            let restored = self.runtime.kept_remote_threads(iid);
            self.hosts
                .cached_threads
                .insert(iid, thread_rows(iid, restored, &HashMap::new()));
        }
        let mut incoming = self.hosts.workspaces.take(&target).unwrap_or_default();
        let dirty_pages = std::mem::take(&mut incoming.dirty_chat_pages);
        let rail_dirty = std::mem::replace(&mut incoming.rail_dirty, false);
        for cid in &dirty_pages {
            incoming.chat_pages.remove(cid);
        }
        self.restore_active_host_workspace(incoming);
        self.async_refresh.threads.host_changed(target);
        if let HostId::Remote(iid) = outgoing_id
            && self.runtime.is_remote_host_connected(iid)
        {
            self.spawn_remote_resync(iid, cx);
        }

        self.subagent_stack.clear();
        self.return_thread = None;
        self.overview_terminals.clear();
        self.overview_terminals_chat_id = None;
        self.overview_artifacts.clear();
        self.async_refresh.repo_project = None;
        self.async_refresh.repo_generation = 0;

        self.sync_right_pane_tabs();
        self.rail_revision = self.rail_revision.wrapping_add(1);
        self.projection_revision = self.projection_revision.wrapping_add(1);
        self.git_revision = self.git_revision.wrapping_add(1);

        match target {
            HostId::Local => {
                if !self.bootstrap_loaded || rail_dirty {
                    self.reload_bootstrap();
                } else {
                    self.queue_visible_chat_loads();
                }
                self.activate_repo_state();
                self.refresh_kept_chat_pages(cx);
            }
            HostId::Remote(iid) => {
                self.runtime.engine().repo_state().watch_project(None);
                if self.runtime.is_remote_host_connected(iid) {
                    self.spawn_remote_resync(iid, cx);
                } else {
                    self.connect_and_sync_remote_host(iid, cx);
                }
            }
        }
        self.ensure_thread_list(cx);
        cx.notify();
    }

    pub(in crate::state) fn store_background_bootstrap_snapshot(
        &mut self,
        host_id: HostId,
        snap: BootstrapSnapshot,
    ) {
        if let HostId::Remote(iid) = host_id {
            self.cache_remote_bootstrap(iid, &snap);
        }
        let entry = self.hosts.workspaces.entry_mut(host_id);
        entry.projects = snap.projects;
        entry.unscoped_chats = snap.unscoped_chats;
        entry.active_project = snap.project;
        entry.bootstrap_loaded = true;
        entry.bootstrap_error = None;
        entry.rail_dirty = true;
        self.async_refresh.threads.host_changed(host_id);
    }

    pub(crate) fn spawn_remote_resync(&mut self, iid: HostInstanceId, cx: &mut Context<Self>) {
        let target = HostId::Remote(iid);
        let running = &mut self.async_refresh.resyncs;
        if let Some(changed_meanwhile) = running.get_mut(&iid) {
            *changed_meanwhile = true;
            return;
        }
        running.insert(iid, false);
        let rt = self.runtime.clone();
        let switch_gen = self.project_switch_gen;
        let active_pid = if self.active_host_id() == target {
            self.active_project.as_ref().map(|p| p.id.clone())
        } else {
            self.hosts
                .workspaces
                .get(&target)
                .and_then(|w| w.active_project.as_ref().map(|p| p.id.clone()))
        };
        let visible_chats = if self.active_host_id() == target {
            self.visible_chat_ids()
        } else {
            Vec::new()
        };
        cx.spawn(async move |this, cx| {
            let res = rt
                .resync_snapshot_for_host(target, active_pid, visible_chats)
                .await;
            let _ = this.update(cx, |s, cx| {
                let changed_meanwhile = s.async_refresh.resyncs.remove(&iid) == Some(true);
                if s.active_host_id() == target {
                    if s.has_remote_project_op_in_flight(target) {
                        s.request_resync_after_remote_project_ops(target);
                        return;
                    }
                    if s.project_switch_gen != switch_gen {
                        s.spawn_remote_resync(iid, cx);
                        return;
                    }
                }
                match res {
                    Ok(mut snap) => {
                        let missed = s.keep_missed_project(target, &mut snap.bootstrap);
                        s.apply_remote_resync_snapshot(iid, snap, cx);
                        if let Some(pid) = missed.filter(|_| s.active_host_id() == target) {
                            s.sync_active_selection_fields();
                            s.spawn_remote_switch_project(target, pid, None, cx);
                        }
                    }
                    Err(err) => {
                        if s.active_host_id() == target {
                            s.bootstrap_error = Some(read_error(err));
                            s.bootstrap_loaded = true;
                        }
                    }
                }
                if changed_meanwhile {
                    s.spawn_remote_resync(iid, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_remote_resync_snapshot(
        &mut self,
        iid: HostInstanceId,
        snap: ResyncSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.cache_remote_bootstrap(iid, &snap.bootstrap);
        self.restore_unsent_work_for_host(iid, &snap.bootstrap);
        self.forget_connection_errors();
        let target = HostId::Remote(iid);
        let mut open_reqs: Vec<OpenRequest> = Vec::with_capacity(snap.open_requests.len());
        for remote in snap.open_requests {
            if let Ok(item) = serde_json::from_value(remote.item_json) {
                open_reqs.push(OpenRequest {
                    item,
                    request_id: remote.request_id,
                    thread_chat_id: remote.thread_chat_id,
                    thread_title: remote.thread_title,
                    binding_id: remote.binding_id,
                });
            }
        }
        if self.active_host_id() == target {
            self.bootstrap_error = None;
            self.set_harnesses(snap.harnesses);
            self.apply_bootstrap_snapshot(snap.bootstrap, None);
            if let Some(repo) = snap.repo_state {
                if let Some(pid) = self.active_repo_project() {
                    self.async_refresh.repo_generation =
                        self.runtime
                            .store_remote_repo_snapshot(iid, &pid, repo.clone());
                    self.async_refresh.repo_project = Some(pid);
                }
                self.repositories = repo;
                self.git_revision = self.git_revision.wrapping_add(1);
            } else if let Some(pid) = self.active_repo_project() {
                self.async_refresh.repo_project = Some(pid.clone());
                self.async_refresh.repo_generation = 0;
                self.refresh_repo_state(&pid, sage_repo_state::RefreshReason::ProjectActivated);
            }
            self.sync_branch_pull_requests();
            self.load_unsaved_remote_files(cx);
            let earlier = &mut self.async_refresh.earlier_edits;
            earlier.retain(|_, earlier| !earlier.has_failed());
            for page_wire in snap.visible_pages {
                let (project_id, chat_id) =
                    (page_wire.project_id.clone(), page_wire.chat_id.clone());
                if let Ok(page) = self.runtime.chat_page_from_wire(page_wire) {
                    self.keep_earlier_edits(
                        &chat_id,
                        &page,
                        (EarlierWork::default(), Vec::new()),
                        cx,
                    );
                    self.apply_chat_page_update(&project_id, &chat_id, page, false, cx);
                    self.keep_edited_lines(&chat_id, cx);
                }
            }
            self.open_requests.replace_list(open_reqs.into());
            self.drop_withdrawn_answers(cx);
            self.reconcile_remote_browser_tabs(iid, &snap.active_browser_tabs, cx);
            self.async_refresh.threads.host_changed(target);
            self.ensure_thread_list(cx);
            self.reload_failed_chats(cx);
        } else {
            if matches!(
                self.runtime.settings().notification_preference(),
                Ok(sage_workbench_store::NotificationPreference::BackgroundTurns)
            ) {
                self.notify_finished_turns_for_host(target, &snap.bootstrap, cx);
            }
            let entry = self.hosts.workspaces.entry_mut(target);
            entry.projects = snap.bootstrap.projects;
            entry.unscoped_chats = snap.bootstrap.unscoped_chats;
            entry.active_project = snap.bootstrap.project;
            entry.bootstrap_loaded = true;
            entry.bootstrap_error = None;
            entry.harnesses = snap.harnesses;
            if let Some(repo) = snap.repo_state {
                entry.repositories = repo;
            }
            let next_reqs: std::sync::Arc<[OpenRequest]> = open_reqs.into();
            let reqs_changed = *entry.open_requests.list() != next_reqs;
            entry.open_requests.replace_list(next_reqs);
            self.drop_withdrawn_answers(cx);
            if reqs_changed {
                self.hosts.open_requests_revision =
                    self.hosts.open_requests_revision.wrapping_add(1);
            }
            self.reconcile_remote_browser_tabs(iid, &snap.active_browser_tabs, cx);
            self.ensure_thread_list(cx);
            self.load_unread_remote_threads(iid, cx);
        }
    }

    pub(super) fn reconcile_remote_browser_tabs(
        &mut self,
        iid: HostInstanceId,
        active: &[RemoteBrowserTabState],
        cx: &mut Context<Self>,
    ) {
        let target = HostId::Remote(iid);
        let active_ids: HashSet<u64> = active.iter().map(|t| t.tab_id).collect();
        let orphaned: Vec<u64> = self
            .remote_browser_leases
            .iter()
            .filter(|(id, l)| l.host_id == target && l.agent_opened && !active_ids.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for tab_id in orphaned {
            self.remote_browser_leases.remove(&tab_id);
            crate::browser::set_tab_host_context(tab_id, HostId::Local, false);
            if self.active_host_id() == target {
                self.mark_browser_tab_unloaded(tab_id, cx);
                self.close_right_pane_tab(RightPaneLens::Browser(tab_id), cx);
            } else {
                self.hosts
                    .workspaces
                    .entry_mut(target)
                    .browser_tabs
                    .retain(|t| t.id != tab_id);
            }
        }
        for remote in active {
            if let Some(existing) = self.remote_browser_leases.get_mut(&remote.tab_id) {
                if existing.host_id != target {
                    continue;
                }
                existing.tab_revision = remote.tab_revision;
                existing.user_control = remote.user_control;
                existing.url = remote.url.clone();
                continue;
            }
            let target_has_tab = if self.active_host_id() == target {
                self.browser_tabs.iter().any(|t| t.id == remote.tab_id)
            } else {
                self.hosts
                    .workspaces
                    .get(&target)
                    .is_some_and(|ws| ws.browser_tabs.iter().any(|t| t.id == remote.tab_id))
            };
            if !target_has_tab {
                continue;
            }
            let collides_other_host = (self.active_host_id() != target
                && self.browser_tabs.iter().any(|t| t.id == remote.tab_id))
                || self.hosts.workspaces.iter().any(|(hid, ws)| {
                    *hid != target && ws.browser_tabs.iter().any(|t| t.id == remote.tab_id)
                });
            if collides_other_host {
                continue;
            }
            self.remote_browser_leases.insert(
                remote.tab_id,
                RemoteBrowserLease {
                    host_id: target,
                    project_id: remote.project_id.clone(),
                    chat_id: remote.chat_id.clone(),
                    tab_revision: remote.tab_revision,
                    user_control: remote.user_control,
                    agent_opened: false,
                    owner_client_id: remote.owner_client_id.clone(),
                    url: remote.url.clone(),
                },
            );
        }
    }

    pub(super) fn needs_resync_on_reconnect(&self, iid: HostInstanceId) -> bool {
        !self.bootstrap_loaded
            || self.bootstrap_error.is_some()
            || self.runtime.remote_host_needs_resync_after_connect(iid)
    }

    /// Collects `(host_id, is_connected, fallback_rail_archived_count)` for Surface Recents (`#1426`).
    pub(crate) fn archived_count_targets(&self) -> Vec<(HostId, bool, usize)> {
        self.all_known_hosts()
            .into_iter()
            .map(|host_id| {
                let fallback = self
                    .chat_containers_on(host_id)
                    .map(|c| c.rail_archived.len())
                    .sum();
                let connected = host_id.is_local() || self.is_host_connected(&host_id);
                (host_id, connected, fallback)
            })
            .collect()
    }

    /// Reports whether `tab_id` has an active remote agent automation lease (`#1439`).
    pub(crate) fn remote_browser_tab_has_active_automation(&self, tab_id: u64) -> bool {
        self.remote_browser_leases
            .get(&tab_id)
            .is_some_and(|lease| !lease.user_control)
    }
}
