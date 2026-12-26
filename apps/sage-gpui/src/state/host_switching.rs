//! `HostId` workspace switching, remote resync application, and auto-connect startup.

#[path = "host_switching_tabs.rs"]
mod tabs;

pub use self::tabs::validate_desktop_external_url;

use std::collections::HashSet;

use gpui::Context;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{RemoteBrowserTabState, ResyncSnapshot};

use super::hosts::HostWorkspaceSnapshot;
use super::remote_browser_mcp::RemoteBrowserLease;
use super::repo_state_ops::empty_repo_status;
use super::{RightPaneLens, SettingsSection, WorkbenchState};

impl WorkbenchState {
    pub fn open_add_remote_host_settings(&mut self, cx: &mut Context<Self>) {
        self.hosts.open_add_host_form = true;
        self.open_settings_section(SettingsSection::RemoteHosts, cx);
    }

    pub fn retry_bootstrap_for_active_host(&mut self, cx: &mut Context<Self>) {
        match self.active_host_id() {
            HostId::Local => self.reload_bootstrap(),
            HostId::Remote(iid) if self.runtime.is_remote_host_connected(iid) => {
                self.spawn_remote_resync(iid, cx);
            }
            HostId::Remote(iid) => self.connect_and_sync_remote_host(iid, cx),
        }
    }

    pub fn switch_host(&mut self, target: HostId, cx: &mut Context<Self>) {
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
        if let Some(outgoing_chat_id) = self.active_chat_id.clone() {
            self.save_right_pane_tabs(outgoing_chat_id);
        }
        self.flush_editor_tabs();
        self.cancel_editor_tabs_save_task();
        let outgoing_snap = self.take_active_host_workspace();
        self.hosts.workspaces.insert(outgoing_id, outgoing_snap);

        self.hosts.active_host_id = target;
        let mut incoming = self.hosts.workspaces.take(&target).unwrap_or_default();
        let dirty_pages = std::mem::take(&mut incoming.dirty_chat_pages);
        let rail_dirty = std::mem::replace(&mut incoming.rail_dirty, false);
        for cid in &dirty_pages {
            incoming.chat_pages.remove(cid);
        }
        self.restore_active_host_workspace(incoming);

        self.subagent_stack.clear();
        self.return_thread = None;
        self.overview_terminals.clear();
        self.overview_terminals_chat_id = None;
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
            }
            HostId::Remote(iid) => {
                if self.runtime.is_remote_host_connected(iid) {
                    self.spawn_remote_resync(iid, cx);
                } else {
                    self.connect_and_sync_remote_host(iid, cx);
                }
            }
        }
        cx.notify();
    }

    fn take_active_host_workspace(&mut self) -> HostWorkspaceSnapshot {
        HostWorkspaceSnapshot {
            projects: std::mem::take(&mut self.projects),
            bootstrap_loaded: std::mem::replace(&mut self.bootstrap_loaded, false),
            bootstrap_error: self.bootstrap_error.take(),
            unscoped_chats: std::mem::take(&mut self.unscoped_chats),
            active_project: self.active_project.take(),
            active_chat_id: self.active_chat_id.take(),
            split_chats: self.split_chats.take(),
            harnesses: std::mem::take(&mut self.harnesses),
            selected_harness_id: self.selected_harness_id.take(),
            selected_model_id: self.selected_model_id.take(),
            selected_effort: self.selected_effort.take(),
            selected_access_mode: self.selected_access_mode.take(),
            harness_models_cache: std::mem::take(&mut self.harness_models_cache),
            chat_pages: std::mem::take(&mut self.chat_pages),
            chat_load_errors: std::mem::take(&mut self.chat_load_errors),
            repositories: std::mem::replace(&mut self.repositories, empty_repo_status()),
            open_requests: std::mem::take(&mut self.open_requests),
            thread_list: std::mem::take(&mut self.async_refresh.threads.list),
            editor_tabs: std::mem::take(&mut self.editor_tabs),
            active_editor_tab_id: self.active_editor_tab_id.take(),
            editor_folders: std::mem::take(&mut self.editor_folders),
            browser_tabs: std::mem::take(&mut self.browser_tabs),
            chat_right_pane_tabs: std::mem::take(&mut self.chat_right_pane_tabs),
            dirty_chat_pages: HashSet::new(),
            rail_dirty: false,
        }
    }

    fn restore_active_host_workspace(&mut self, snap: HostWorkspaceSnapshot) {
        self.projects = snap.projects;
        self.bootstrap_loaded = snap.bootstrap_loaded;
        self.bootstrap_error = snap.bootstrap_error;
        self.unscoped_chats = snap.unscoped_chats;
        self.active_project = snap.active_project;
        self.active_chat_id = snap.active_chat_id;
        self.split_chats = snap.split_chats;
        self.harnesses = snap.harnesses;
        self.selected_harness_id = snap.selected_harness_id;
        self.selected_model_id = snap.selected_model_id;
        self.selected_effort = snap.selected_effort;
        self.selected_access_mode = snap.selected_access_mode;
        self.harness_models_cache = snap.harness_models_cache;
        self.chat_pages = snap.chat_pages;
        self.chat_load_errors = snap.chat_load_errors;
        self.repositories = snap.repositories;
        self.open_requests = snap.open_requests;
        self.async_refresh.threads.list = snap.thread_list;
        self.editor_tabs = snap.editor_tabs;
        self.active_editor_tab_id = snap.active_editor_tab_id;
        self.editor_folders = snap.editor_folders;
        self.browser_tabs = snap.browser_tabs;
        self.chat_right_pane_tabs = snap.chat_right_pane_tabs;
    }

    pub fn select_or_connect_saved_host(&mut self, host_id: String, cx: &mut Context<Self>) {
        if let Ok(iid) = HostInstanceId::parse(&host_id) {
            return self.switch_host(HostId::Remote(iid), cx);
        }
        let name = self
            .hosts
            .records
            .iter()
            .find(|r| r.host_id == host_id)
            .map_or_else(|| host_id.clone(), |r| r.display_name.clone());
        self.connect_host_key(host_id, name, true, cx);
    }

    pub(crate) fn connect_and_sync_remote_host(
        &mut self,
        iid: HostInstanceId,
        cx: &mut Context<Self>,
    ) {
        let Some(rec) = self.hosts.record_for(iid).cloned() else {
            return;
        };
        self.connect_host_key(rec.host_id, rec.display_name, false, cx);
    }

    fn connect_host_key(
        &mut self,
        host_key: String,
        display_name: String,
        switch_on_connect: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime.register_transport_notice_sink();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.connect_remote_host(&host_key).await;
            let _ = this.update(cx, |s, cx| {
                s.refresh_host_registry();
                match res {
                    Ok(rec) => {
                        if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                            if switch_on_connect {
                                s.switch_host(HostId::Remote(iid), cx);
                            } else {
                                s.spawn_remote_resync(iid, cx);
                            }
                        }
                    }
                    Err(err) => {
                        if let Ok(iid) = HostInstanceId::parse(&host_key)
                            && s.active_host_id() == HostId::Remote(iid)
                        {
                            s.bootstrap_error = Some(err.clone());
                            s.bootstrap_loaded = true;
                        }
                        s.push_toast(format!("Could not connect to {display_name}: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_remote_resync(&mut self, iid: HostInstanceId, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        let active_pid = if self.active_host_id() == HostId::Remote(iid) {
            self.active_project.as_ref().map(|p| p.id.clone())
        } else {
            self.hosts
                .workspaces
                .get(&HostId::Remote(iid))
                .and_then(|w| w.active_project.as_ref().map(|p| p.id.clone()))
        };
        let visible_chats = if self.active_host_id() == HostId::Remote(iid) {
            self.visible_chat_ids()
        } else {
            Vec::new()
        };
        cx.spawn(async move |this, cx| {
            let res = rt
                .resync_snapshot_for_host(HostId::Remote(iid), active_pid, visible_chats)
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(snap) => s.apply_remote_resync_snapshot(iid, snap, cx),
                    Err(err) => {
                        if s.active_host_id() == HostId::Remote(iid) {
                            s.bootstrap_error = Some(err.to_string());
                            s.bootstrap_loaded = true;
                        }
                    }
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
            self.harnesses = snap.harnesses;
            self.apply_bootstrap_snapshot(snap.bootstrap, None);
            if let Some(repo) = snap.repo_state {
                self.repositories = repo;
                self.git_revision = self.git_revision.wrapping_add(1);
            }
            for page_wire in snap.visible_pages {
                if let Ok(page) =
                    serde_json::from_value::<sage_acp_store::AcpChatPage>(page_wire.page_json)
                {
                    self.apply_chat_page_update(
                        &page_wire.project_id,
                        &page_wire.chat_id,
                        page,
                        false,
                        cx,
                    );
                }
            }
            self.open_requests.replace_list(open_reqs.into());
            self.reconcile_remote_browser_tabs(iid, &snap.active_browser_tabs, cx);
            self.async_refresh.threads.all_changed();
            self.ensure_thread_list(cx);
        } else {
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
            if reqs_changed {
                self.hosts.open_requests_revision =
                    self.hosts.open_requests_revision.wrapping_add(1);
            }
            self.reconcile_remote_browser_tabs(iid, &snap.active_browser_tabs, cx);
            self.ensure_thread_list(cx);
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

    pub fn start_auto_connect_saved_hosts(&mut self, cx: &mut Context<Self>) {
        if self.hosts.auto_connect_started {
            return;
        }
        self.hosts.auto_connect_started = true;
        self.refresh_host_registry();
        let auto_hosts: Vec<HostInstanceId> = self
            .hosts
            .records
            .iter()
            .filter(|r| r.auto_connect)
            .filter_map(|r| HostInstanceId::parse(&r.host_id).ok())
            .filter(|iid| !self.runtime.is_remote_host_connected(*iid))
            .collect();
        for iid in auto_hosts {
            self.hosts
                .statuses
                .entry(iid)
                .or_insert(HostConnectionState::Disconnected);
            self.connect_and_sync_remote_host(iid, cx);
        }
    }
}
