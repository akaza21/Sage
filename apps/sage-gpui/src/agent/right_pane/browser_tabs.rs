//! Multi-tab browser lifecycle in the Agent right pane (`B1`, `B2`): per-tab `BrowserPane`
//! mounting, inactive frame-capture sleep and idle unmount with URL/title preservation, and
//! background loopback dev-server discovery for New Tab suggestions.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, Window};

use crate::browser::{BrowserPane, COMMON_DEV_PORTS, detect_local_dev_servers};
use crate::state::RightPaneLens;

use super::AgentRightPane;

const BROWSER_IDLE_SLEEP_SECS: u64 = 60;

impl AgentRightPane {
    pub(super) fn cancel_browser_idle_sleep(&mut self, id: u64) {
        self.browser_sleep_tasks.remove(&id);
    }

    pub(super) fn schedule_browser_idle_sleep(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.browser_sleep_tasks.contains_key(&id) || !self.browsers.contains_key(&id) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(BROWSER_IDLE_SLEEP_SECS))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.sleep_inactive_browser_tab(id, cx);
            });
        });
        self.browser_sleep_tasks.insert(id, task);
    }

    /// Unmounts an inactive browser tab after its idle period while preserving its URL and title
    /// in `WorkbenchState::browser_tabs` so reactivating the tab restores the page (`B1`).
    pub(crate) fn sleep_inactive_browser_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.browser_sleep_tasks.remove(&id);
        let visible = {
            let s = self.state.read(cx);
            s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                && s.right_pane_open
                && s.right_pane_lens == RightPaneLens::Browser(id)
        };
        if visible {
            return;
        }
        if let Some(browser) = self.browsers.remove(&id) {
            let (url, title) = {
                let b = browser.read(cx);
                (
                    b.current_url().map(str::to_owned),
                    b.tab_title().map(str::to_owned),
                )
            };
            self.state.update(cx, |s, cx| {
                s.update_browser_tab_meta(id, url, title, Some(true), cx);
            });
            cx.notify();
        }
    }

    pub(super) fn ensure_browser_tab(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        self.cancel_browser_idle_sleep(id);
        if let Some(browser) = self.browsers.get(&id) {
            browser.update(cx, |b, cx| b.set_visible(true, cx));
            return browser.clone();
        }
        let saved_url = self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .and_then(|m| m.sleeping.then(|| m.url.clone()).flatten());
        let state = self.state.clone();
        let browser = cx.new(|cx| BrowserPane::new_for_tab(state, id, window, cx));
        self.browsers.insert(id, browser.clone());
        self.state.update(cx, |s, cx| {
            s.update_browser_tab_meta(id, None, None, Some(false), cx);
        });
        if let Some(url) = saved_url {
            browser.update(cx, |b, cx| b.load_url(url, window, cx));
        }
        browser
    }

    pub(super) fn sync_browser_tabs_lifecycle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pending_navs, open_ids, active_visible_id) = self.state.update(cx, |s, _| {
            let navs = std::mem::take(&mut s.pending_browser_navs);
            let open: HashSet<u64> = s.browser_tabs.iter().map(|t| t.id).collect();
            let active = (s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                && s.right_pane_open)
                .then_some(s.right_pane_lens)
                .and_then(|l| match l {
                    RightPaneLens::Browser(id) => Some(id),
                    _ => None,
                });
            (navs, open, active)
        });
        self.browsers.retain(|id, _| open_ids.contains(id));
        self.browser_sleep_tasks
            .retain(|id, _| open_ids.contains(id));
        for (id, url) in pending_navs {
            if !open_ids.contains(&id) {
                continue;
            }
            let browser = self.ensure_browser_tab(id, window, cx);
            browser.update(cx, |pane, cx| pane.load_url(url, window, cx));
        }
        let live_ids: Vec<u64> = self.browsers.keys().copied().collect();
        for id in live_ids {
            if Some(id) == active_visible_id {
                self.cancel_browser_idle_sleep(id);
                if let Some(b) = self.browsers.get(&id) {
                    b.update(cx, |pane, cx| pane.set_visible(true, cx));
                }
            } else {
                if let Some(b) = self.browsers.get(&id) {
                    b.update(cx, |pane, cx| pane.set_visible(false, cx));
                }
                self.schedule_browser_idle_sleep(id, cx);
            }
        }
    }

    pub(super) fn open_preview_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = self
            .state
            .update(cx, |s, cx| s.open_new_browser_tab(Some(url), cx));
        if tab_id.is_some() {
            self.sync_browser_tabs_lifecycle(window, cx);
        }
        cx.notify();
    }

    pub(super) fn probe_dev_servers_async(&mut self, cx: &mut Context<Self>) {
        if self.dev_probe_task.is_some() {
            return;
        }
        self.dev_probe_task = Some(cx.spawn(async move |this, cx| {
            let ports = cx
                .background_executor()
                .spawn(async { detect_local_dev_servers(COMMON_DEV_PORTS) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.dev_probe_task = None;
                if pane.detected_dev_ports != ports {
                    pane.detected_dev_ports = ports;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn browser_label_for_tab(
        &self,
        meta: &crate::state::BrowserTabMeta,
        cx: &Context<Self>,
    ) -> String {
        let live_title = self
            .browsers
            .get(&meta.id)
            .and_then(|b| b.read(cx).tab_title().map(str::to_owned));
        if let Some(t) = live_title.or_else(|| meta.title.clone())
            && !t.trim().is_empty()
        {
            return t;
        }
        let live_url = self
            .browsers
            .get(&meta.id)
            .and_then(|b| b.read(cx).current_url().map(str::to_owned))
            .or_else(|| meta.url.clone());
        if let Some(u) = live_url
            && let Ok(parsed) = url::Url::parse(&u)
            && let Some(host) = parsed.host_str()
        {
            return match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
        }
        "Browser".to_owned()
    }
}
