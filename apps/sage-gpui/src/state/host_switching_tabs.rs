//! Remote browser tab control handover and `BrowserTabSync` emission on `WorkbenchState`.

use gpui::Context;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::BrowserTabSyncEvent;

use crate::state::WorkbenchState;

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
}
