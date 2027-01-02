//! Bridges `AgentRightPane` browser tab lifecycle transitions to `BrowserPane::teardown_for_unload`,
//! `BrowserAttachments` (`suspend_tab` / `unload_tab` / `has_active_automation_for_tab`), and
//! `#1385` owner memory reporting (`#1439`).

use gpui::{Context, Entity};
use sage_resource_monitor::OwnerMemoryStat;

use sage_gpui_core::browser::{BrowserPane, shared_host_memory_bytes};

use super::super::AgentRightPane;

pub(super) fn tab_attachment_label(id: u64) -> String {
    format!("browser-{id}")
}

impl AgentRightPane {
    /// Reports live browser tab lifecycle memory and counts for `#1385` soak accounting.
    pub fn browser_tabs_owner_memory_stat(&self) -> OwnerMemoryStat {
        self.browser_lifecycle
            .owner_memory_stat(shared_host_memory_bytes())
    }

    pub(super) fn suspend_browser_tab_attachment(&self, id: u64, cx: &Context<Self>) {
        let label = tab_attachment_label(id);
        self.state
            .read(cx)
            .runtime
            .engine()
            .acp()
            .suspend_browser_tab(&label);
    }

    pub(super) fn unload_browser_tab_attachment(&self, id: u64, cx: &Context<Self>) {
        let label = tab_attachment_label(id);
        self.state
            .read(cx)
            .runtime
            .engine()
            .acp()
            .unload_browser_tab(&label);
    }

    pub(super) fn teardown_and_unregister_browser(
        &self,
        id: u64,
        browser: Entity<BrowserPane>,
        cx: &mut Context<Self>,
    ) {
        browser.update(cx, |pane, cx| pane.teardown_for_unload(cx));
        self.unload_browser_tab_attachment(id, cx);
        self.state.update(cx, |s, _| s.browser_panes.unregister(id));
    }

    pub(super) fn tab_activity_protections(&self, id: u64, cx: &Context<Self>) -> (bool, bool) {
        let active_downloads = self
            .browsers
            .get(&id)
            .is_some_and(|browser| browser.read(cx).has_active_downloads());
        let state = self.state.read(cx);
        let label = tab_attachment_label(id);
        let automation_active = state
            .runtime
            .engine()
            .acp()
            .has_active_browser_automation(&label)
            || state.remote_browser_tab_has_active_automation(id);
        (active_downloads, automation_active)
    }
}
