//! Remote browser tab control handover and `BrowserTabSync` emission on `WorkbenchState`.

use std::collections::HashSet;

use gpui::Context;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::BrowserTabSyncEvent;

use crate::state::HostWorkspaceSnapshot;
use crate::state::repo_state_ops::empty_repo_status;
use crate::state::{SettingsSection, WorkbenchState};

const MAX_EXTERNAL_URL_BYTES: usize = 2048;

pub fn validate_desktop_external_url(raw: &str) -> Result<String, &'static str> {
    if raw.len() > MAX_EXTERNAL_URL_BYTES || raw.chars().any(char::is_control) || raw.contains('\\')
    {
        return Err("Blocked unsafe external URL from host.");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty external URL.");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "Malformed external URL.")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err("Only http:// and https:// URLs without credentials are allowed.");
    }
    Ok(parsed.to_string())
}

impl WorkbenchState {
    pub fn remote_browser_lease_host(&self, tab_id: u64) -> Option<HostId> {
        self.remote_browser_leases.get(&tab_id).map(|l| l.host_id)
    }

    pub fn take_over_remote_browser_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        self.set_remote_user_control(tab_id, true, cx);
    }

    pub fn hand_back_remote_browser_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        self.set_remote_user_control(tab_id, false, cx);
    }

    fn set_remote_user_control(&mut self, tab_id: u64, user_control: bool, cx: &mut Context<Self>) {
        let Some(lease) = self.remote_browser_leases.get_mut(&tab_id) else {
            return;
        };
        if lease.user_control == user_control {
            return;
        }
        lease.user_control = user_control;
        let (host_id, pid, cid) = (
            lease.host_id,
            lease.project_id.clone(),
            lease.chat_id.clone(),
        );
        crate::browser::set_tab_host_context(tab_id, host_id, !user_control);
        if let Some(pane) = self.browser_panes.get(tab_id) {
            pane.update(cx, |p, cx| p.apply_remote_agent_control(!user_control, cx));
        }
        let tab_label = format!("browser-{tab_id}");
        let ev = if user_control {
            BrowserTabSyncEvent::TakeOver { tab_label }
        } else {
            BrowserTabSyncEvent::HandBack { tab_label }
        };
        self.emit_browser_tab_sync(host_id, pid, cid, ev);
        cx.notify();
    }

    pub(in crate::state) fn emit_browser_tab_sync(
        &self,
        host_id: HostId,
        project_id: SageProjectId,
        chat_id: SageChatId,
        event: BrowserTabSyncEvent,
    ) {
        if host_id.is_local() {
            return;
        }
        let rt = self.runtime.clone();
        rt.tokio_handle().spawn(async move {
            let _ = rt
                .send_browser_tab_sync(host_id, project_id, chat_id, event)
                .await;
        });
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "background host draft send handoff"
    )]
    pub(in crate::state) fn finish_background_host_draft(
        &mut self,
        host_id: HostId,
        project_id: String,
        chat_id: String,
        snap: sage_domain::project::BootstrapSnapshot,
        page: Option<sage_acp_store::AcpChatPage>,
        pending_snap: Option<super::super::PendingSendSnapshot>,
        pending_turn: Option<super::super::PendingSendTurn>,
        mut req: crate::runtime::SendPromptRequest,
        intent_id: Option<sage_acp_protocol::contract::ClientIntentId>,
    ) {
        let ws = self.hosts.workspaces.entry_mut(host_id);
        ws.projects = snap.projects;
        ws.unscoped_chats = snap.unscoped_chats;
        if let Some(page) = page {
            let mut cache = sage_ui_model::ChatViewModelCache::new();
            let view = cache.apply_page(&page).clone();
            ws.chat_pages.insert(
                chat_id.clone(),
                super::super::LoadedChat { page, cache, view },
            );
        }
        if let (Some(snap), Some(turn)) = (pending_snap, pending_turn) {
            self.insert_pending_send(chat_id.clone(), snap, turn);
            self.mark_sending(&chat_id, None);
        }
        req.project_id = project_id;
        req.chat_id = chat_id;
        self.send_when_marked_on_host(host_id, req, intent_id);
    }

    pub fn open_add_remote_host_settings(&mut self, cx: &mut Context<Self>) {
        self.hosts.open_add_host_form = true;
        self.open_settings_section(SettingsSection::RemoteHosts, cx);
    }

    pub fn retry_bootstrap_for_active_host(&mut self, cx: &mut Context<Self>) {
        self.async_refresh.threads.host_changed(HostId::Local);
        match self.active_host_id() {
            HostId::Local => self.reload_bootstrap(),
            HostId::Remote(iid) if self.runtime.is_remote_host_connected(iid) => {
                self.spawn_remote_resync(iid, cx);
            }
            host_id if self.is_host_reconnecting(&host_id) => self.runtime.check_connections(),
            HostId::Remote(iid) => self.connect_and_sync_remote_host(iid, cx),
        }
    }

    pub fn start_auto_connect_saved_hosts(&mut self, cx: &mut Context<Self>) {
        if self.hosts.auto_connect_started {
            return;
        }
        self.hosts.auto_connect_started = true;
        self.runtime.follow_sharing_preferences();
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

    pub(super) fn take_active_host_workspace(&mut self) -> HostWorkspaceSnapshot {
        self.async_refresh.threads.list.cancel_in_flight_load();
        HostWorkspaceSnapshot {
            projects: std::mem::take(&mut self.projects),
            bootstrap_loaded: std::mem::replace(&mut self.bootstrap_loaded, false),
            bootstrap_error: self.bootstrap_error.take(),
            unscoped_chats: std::mem::take(&mut self.unscoped_chats),
            active_project: self.active_project.take(),
            active_chat_id: self.active_chat_id.take(),
            split_chats: self.split_chats.take(),
            harnesses: std::mem::take(&mut self.harnesses),
            new_thread: self.take_new_thread(),
            selected_harness_id: self.selected_harness_id.take(),
            selected_model_id: self.selected_model_id.take(),
            selected_effort: self.selected_effort.take(),
            selected_access_mode: self.selected_access_mode.take(),
            harness_models_cache: std::mem::take(&mut self.harness_models_cache),
            chat_pages: std::mem::take(&mut self.chat_pages),
            chat_load_errors: std::mem::take(&mut self.chat_load_errors),
            repositories: std::mem::replace(&mut self.repositories, empty_repo_status()),
            open_requests: self.open_requests.take_requests(),
            editor_tabs: std::mem::take(&mut self.editor_tabs),
            active_editor_tab_id: self.active_editor_tab_id.take(),
            editor_folders: std::mem::take(&mut self.editor_folders),
            browser_tabs: std::mem::take(&mut self.browser_tabs),
            chat_right_pane_tabs: std::mem::take(&mut self.chat_right_pane_tabs),
            dirty_chat_pages: HashSet::new(),
            rail_dirty: false,
        }
    }

    pub(super) fn restore_active_host_workspace(&mut self, snap: HostWorkspaceSnapshot) {
        self.projects = snap.projects;
        self.bootstrap_loaded = snap.bootstrap_loaded;
        self.bootstrap_error = snap.bootstrap_error;
        self.unscoped_chats = snap.unscoped_chats;
        self.active_project = snap.active_project;
        self.active_chat_id = snap.active_chat_id;
        self.split_chats = snap.split_chats;
        self.harnesses = snap.harnesses;
        self.restore_new_thread(snap.new_thread);
        self.selected_harness_id = snap.selected_harness_id;
        self.selected_model_id = snap.selected_model_id;
        self.selected_effort = snap.selected_effort;
        self.selected_access_mode = snap.selected_access_mode;
        self.harness_models_cache = snap.harness_models_cache;
        self.chat_pages = snap.chat_pages;
        self.chat_load_errors = snap.chat_load_errors;
        self.repositories = snap.repositories;
        self.open_requests.show_requests(snap.open_requests);
        self.editor_tabs = snap.editor_tabs;
        self.active_editor_tab_id = snap.active_editor_tab_id;
        self.editor_folders = snap.editor_folders;
        self.browser_tabs = snap.browser_tabs;
        self.chat_right_pane_tabs = snap.chat_right_pane_tabs;
        self.refresh_new_thread_defaults();
    }
}
