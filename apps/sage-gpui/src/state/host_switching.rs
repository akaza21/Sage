//! `HostId` workspace switching, remote resync application, and auto-connect startup.

#[path = "host_switching_tabs.rs"]
mod tabs;

pub use self::tabs::validate_desktop_external_url;

use std::collections::HashSet;
use std::time::Duration;

use gpui::Context;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{RemoteBrowserTabState, ResyncSnapshot};
use sage_workbench_store::RemoteHostRecord;

use super::remote_browser_mcp::RemoteBrowserLease;
use super::{RightPaneLens, WorkbenchState};
use crate::runtime::read_error;

const FIRST_RETRY_PAUSE: Duration = Duration::from_secs(5);
const MAX_RETRY_DOUBLINGS: u32 = 6;

impl WorkbenchState {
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
        snap: sage_domain::project::BootstrapSnapshot,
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
        self.connect_host_key(host_id, name, true, 0, cx);
    }

    pub(crate) fn connect_and_sync_remote_host(
        &mut self,
        iid: HostInstanceId,
        cx: &mut Context<Self>,
    ) {
        let Some(rec) = self.hosts.record_for(iid).cloned() else {
            return;
        };
        self.connect_host_key(rec.host_id, rec.display_name, false, 0, cx);
    }

    fn connect_host_key(
        &mut self,
        host_key: String,
        display_name: String,
        switch_on_connect: bool,
        earlier_tries: u32,
        cx: &mut Context<Self>,
    ) {
        self.runtime.register_transport_notice_sink();
        self.runtime.mark_host_connecting(&host_key);
        self.refresh_host_registry();
        self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
        cx.notify();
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
                    Err(_) if s.is_connected_key(&host_key) => {}
                    Err(err) => {
                        let friendly = crate::runtime::friendly_connect_error(&display_name, &err);
                        if let Ok(iid) = HostInstanceId::parse(&host_key)
                            && s.active_host_id() == HostId::Remote(iid)
                        {
                            s.bootstrap_error = Some(friendly.clone());
                            s.bootstrap_loaded = true;
                        }
                        if earlier_tries == 0 {
                            s.push_toast(friendly, true);
                        }
                        s.connect_later(&host_key, earlier_tries, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn connect_later(
        &mut self,
        host_id: &str,
        earlier_tries: u32,
        cx: &mut Context<Self>,
    ) {
        let HostConnectionState::Failed { error } = self.runtime.host_connection_state(host_id)
        else {
            return;
        };
        let record = self.hosts.records.iter().find(|r| r.host_id == host_id);
        let Some(record) = record.filter(|_| !error.needs_a_person()).cloned() else {
            return;
        };
        let is_shown = HostInstanceId::parse(host_id)
            .is_ok_and(|iid| self.active_host_id() == HostId::Remote(iid));
        if !record.auto_connect && !is_shown {
            return;
        }
        let pause = FIRST_RETRY_PAUSE * 2_u32.pow(earlier_tries.min(MAX_RETRY_DOUBLINGS));
        let retry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let _ = this.update(cx, |s, cx| {
                s.connect_again(record, earlier_tries + 1, cx);
            });
        });
        self.hosts.connect_retries.insert(host_id.to_owned(), retry);
    }

    fn connect_again(&mut self, record: RemoteHostRecord, tries: u32, cx: &mut Context<Self>) {
        self.connect_host_key(record.host_id, record.display_name, false, tries, cx);
    }

    pub(crate) fn hurry_remote_connections(&mut self, cx: &mut Context<Self>) {
        self.runtime.hurry_reconnects();
        let waiting = std::mem::take(&mut self.hosts.connect_retries);
        let records = self.hosts.records.iter();
        let due: Vec<_> = records
            .filter(|record| waiting.contains_key(&record.host_id))
            .cloned()
            .collect();
        for record in due {
            self.connect_again(record, 1, cx);
        }
    }

    pub(crate) fn show_sign_in_question(&mut self, cx: &mut Context<Self>) {
        self.hosts.sign_in_question = self.runtime.sign_in_question();
        cx.notify();
    }

    fn is_connected_key(&self, host_key: &str) -> bool {
        HostInstanceId::parse(host_key).is_ok_and(|iid| self.runtime.is_remote_host_connected(iid))
    }

    pub(crate) fn spawn_remote_resync(&mut self, iid: HostInstanceId, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        let target = HostId::Remote(iid);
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
                    Ok(snap) => s.apply_remote_resync_snapshot(iid, snap, cx),
                    Err(err) => {
                        if s.active_host_id() == target {
                            s.bootstrap_error = Some(read_error(err));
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
            let needs_harness_probe = snap
                .harnesses
                .iter()
                .any(|h| h.install_state == "detecting" || h.version_checking);
            self.harnesses = snap.harnesses;
            self.apply_bootstrap_snapshot(snap.bootstrap, None);
            if needs_harness_probe {
                self.runtime.discover_harnesses_for_host(target, false);
            }
            if let Some(repo) = snap.repo_state {
                if let Some(pid) = self.active_repo_project() {
                    self.runtime
                        .store_remote_repo_snapshot(iid, &pid, repo.clone());
                    self.async_refresh.repo_project = Some(pid);
                }
                self.repositories = repo;
                self.git_revision = self.git_revision.wrapping_add(1);
            } else if let Some(pid) = self.active_repo_project() {
                self.async_refresh.repo_project = Some(pid.clone());
                self.refresh_repo_state(&pid, sage_repo_state::RefreshReason::ProjectActivated);
            }
            self.sync_branch_pull_requests();
            self.load_unsaved_remote_files(cx);
            for page_wire in snap.visible_pages {
                let (project_id, chat_id) =
                    (page_wire.project_id.clone(), page_wire.chat_id.clone());
                if let Ok(page) = self.runtime.chat_page_from_wire(page_wire) {
                    self.apply_chat_page_update(&project_id, &chat_id, page, false, cx);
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
}
