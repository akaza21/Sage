//! Remote browser tab control handover and `BrowserTabSync` emission on `WorkbenchState`.

use gpui::Context;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::BrowserTabSyncEvent;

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
        match self.active_host_id() {
            HostId::Local => self.reload_bootstrap(),
            HostId::Remote(iid) if self.runtime.is_remote_host_connected(iid) => {
                self.spawn_remote_resync(iid, cx);
            }
            HostId::Remote(iid) => self.connect_and_sync_remote_host(iid, cx),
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
