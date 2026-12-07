//! Virtualized WebView2 live-pool manager: enforces `LIVE_WEBVIEW_SOFT_CAP` by
//! hibernating the least-recently-active hidden/frozen unheld tabs to 0 MiB
//! while keeping their logical state and shared disk cookies intact.

use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, Webview};

use super::{
    BrowserState, BrowserTab, BrowserTabs, LIVE_WEBVIEW_SOFT_CAP, lifecycle,
    residency::{ResidencyHold, ResidencyTier},
};

impl<T> BrowserTabs<T> {
    /// Selects least-recently-active hidden/frozen unheld tabs to hibernate so
    /// the live WebView pool stays within `soft_cap`.
    pub(super) fn select_lru_evictions(
        &self,
        soft_cap: usize,
        exclude: Option<&str>,
        mut hold_for: impl FnMut(&str, &BrowserTab<T>) -> ResidencyHold,
    ) -> Vec<String> {
        if self.entries.len() <= soft_cap {
            return Vec::new();
        }
        let excess = self.entries.len() - soft_cap;
        let mut candidates: Vec<(Instant, String)> = self
            .entries
            .iter()
            .filter(|(label, tab)| {
                exclude != Some(label.as_str())
                    && !matches!(tab.residency, ResidencyTier::Active)
                    && !self.closing.contains(label.as_str())
                    && !self.opening.contains(label.as_str())
                    && !self.hibernating.contains(label.as_str())
                    && !hold_for(label, tab).blocks_sleep()
            })
            .map(|(label, tab)| (tab.last_active_at, label.clone()))
            .collect();
        candidates.sort_by_key(|(last_active, _)| *last_active);
        candidates
            .into_iter()
            .take(excess)
            .map(|(_, label)| label)
            .collect()
    }
}

pub(crate) async fn evict_lru_excess(app: &AppHandle, state: &BrowserState, exclude: Option<&str>) {
    let to_hibernate: Vec<(String, Webview)> = {
        let acp = &app.state::<crate::state::AppState>().acp;
        let Ok(mut tabs) = state.tabs.lock() else {
            return;
        };
        let downloads = state.downloads.lock().ok();
        let permissions = state.permissions.lock().ok();
        let labels =
            tabs.select_lru_evictions(LIVE_WEBVIEW_SOFT_CAP, exclude, |label, tab| ResidencyHold {
                agent_held: acp.browser_agent_control(label).is_some(),
                active_downloads: downloads
                    .as_ref()
                    .map_or(0, |registry| registry.views(label).len()),
                annotating: state.annotate.is_annotating(label) || state.annotate.is_frozen(label),
                pending_permissions: permissions
                    .as_ref()
                    .map_or(0, |perms| perms.pending(label).len()),
                loading: tab.nav.loading,
                covered: tab.covered,
                keep_alive: tab.keep_alive,
            });
        labels
            .into_iter()
            .filter_map(|label| tabs.prepare_hibernate(&label).map(|h| (label, h)))
            .collect()
    };
    hibernate_webviews(app, state, to_hibernate).await;
}

pub(super) async fn hibernate_webviews(
    app: &AppHandle,
    state: &BrowserState,
    to_hibernate: Vec<(String, Webview)>,
) {
    for (label, webview) in to_hibernate {
        #[cfg(windows)]
        let _ = super::devtools::detach(&webview);
        let closed =
            lifecycle::close_webview_on_main_thread(app, &state.tabs, webview.clone(), false).await;
        if let Ok(mut tabs) = state.tabs.lock() {
            if closed.is_ok() {
                tabs.hibernating.remove(&label);
            } else {
                tabs.rollback_hibernate(&label, webview);
            }
        }
        if closed.is_ok() {
            let _ = app.emit_to(
                "main",
                "browser:residency",
                serde_json::json!({ "tabId": label, "tier": "hibernated" }),
            );
        }
    }
}
