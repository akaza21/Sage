//! Pinned-app browser tab identity, Global cross-project reuse (`T1.1`), durable `pinned_app_id`
//! persistence (`F2`), SSO-safe origin matching (`F8`), and rail hover signal (`T1.5`, `F6`).

use gpui::Context;
use sage_workbench_store::PinnedAppScope;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};
use crate::browser::{normalize_pin_url, origin_of_url, validate_and_normalize_url};

use super::super::browser_tab_writer::PersistOp;
use super::super::{BrowserTabMeta, HoveredRailPinnedApp, RightPaneLens, WorkbenchState};

fn tab_on_app_origin(tab: &BrowserTabMeta, target_origin: Option<&str>) -> bool {
    let Some(expected) = target_origin else {
        return true;
    };
    tab.url
        .as_deref()
        .is_none_or(|u| u.trim().is_empty() || origin_of_url(u).as_deref() == Some(expected))
}

impl WorkbenchState {
    /// Opens or focuses a pinned web app tab, preserving `pinned_app_id` across redirects, SSO
    /// round-trips, and restarts (`F2`/`F8`), and reusing `PinnedAppScope::Global` tabs across
    /// projects without spawning a second Chromium renderer (`T1.1`).
    pub fn open_or_focus_pinned_app(
        &mut self,
        app_id: String,
        url: String,
        scope: PinnedAppScope,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let normalized = match validate_and_normalize_url(&url) {
            Ok(parsed) => parsed.to_string(),
            Err(err) => {
                self.push_toast(err, true);
                cx.notify();
                return None;
            }
        };
        let norm_key = normalize_pin_url(&normalized);
        let target_origin = origin_of_url(&normalized);
        let active_pid = self.active_project.as_ref().map(|p| p.id.clone());

        if let Some(id) = self.browser_tabs.iter().find_map(|t| {
            (t.project_id == active_pid
                && t.pinned_app_id.as_deref() == Some(app_id.as_str())
                && tab_on_app_origin(t, target_origin.as_deref()))
            .then_some(t.id)
        }) {
            self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
            return Some(id);
        }

        if let Some(id) = self.browser_tabs.iter_mut().find_map(|t| {
            let matches_url = norm_key.is_some()
                && t.url
                    .as_deref()
                    .and_then(normalize_pin_url)
                    .is_some_and(|u| Some(u) == norm_key);
            if t.project_id == active_pid && matches_url {
                t.pinned_app_id = Some(app_id.clone());
                Some(t.id)
            } else {
                None
            }
        }) {
            if let Some(row) = self.persisted_row_for(id) {
                self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
            }
            self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
            return Some(id);
        }

        if scope == PinnedAppScope::Global {
            let active_count = self
                .browser_tabs
                .iter()
                .filter(|t| t.project_id == active_pid)
                .count();
            if active_count < MAX_BROWSER_TABS_PER_PROJECT {
                let candidate = self.find_global_pinned_tab_idx(
                    &app_id,
                    norm_key.as_deref(),
                    target_origin.as_deref(),
                );
                if let Some(idx) = candidate {
                    let id = {
                        let tab = &mut self.browser_tabs[idx];
                        tab.project_id = active_pid;
                        tab.pinned_app_id = Some(app_id);
                        tab.id
                    };
                    if !self.right_pane_tabs.contains(&RightPaneLens::Browser(id)) {
                        self.right_pane_tabs.push(RightPaneLens::Browser(id));
                    }
                    if let Some(row) = self.persisted_row_for(id) {
                        self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
                    }
                    self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
                    return Some(id);
                }
            }
        }

        let id =
            self.insert_browser_tab_internal(None, active_pid, Some(normalized), None, true, cx)?;
        if let Some(meta) = self.browser_tabs.iter_mut().find(|t| t.id == id) {
            meta.pinned_app_id = Some(app_id);
        }
        if let Some(row) = self.persisted_row_for(id) {
            self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
        }
        cx.notify();
        Some(id)
    }

    fn find_global_pinned_tab_idx(
        &self,
        app_id: &str,
        norm_key: Option<&str>,
        target_origin: Option<&str>,
    ) -> Option<usize> {
        let matches = |t: &BrowserTabMeta| {
            (t.pinned_app_id.as_deref() == Some(app_id) && tab_on_app_origin(t, target_origin))
                || norm_key.is_some_and(|k| {
                    t.url.as_deref().and_then(normalize_pin_url).as_deref() == Some(k)
                })
        };
        self.browser_tabs
            .iter()
            .position(|t| matches(t) && t.lifecycle_state != BrowserTabState::Unloaded)
            .or_else(|| self.browser_tabs.iter().position(matches))
    }

    pub fn set_hovered_rail_pinned_app(
        &mut self,
        next: Option<HoveredRailPinnedApp>,
        source_app_id: &str,
        cx: &mut Context<Self>,
    ) {
        let changed = match next {
            Some(target) if self.hovered_rail_pinned_app.as_ref() != Some(&target) => {
                self.hovered_rail_pinned_app = Some(target);
                true
            }
            None if self
                .hovered_rail_pinned_app
                .as_ref()
                .is_some_and(|cur| cur.app_id == source_app_id) =>
            {
                self.hovered_rail_pinned_app = None;
                true
            }
            _ => false,
        };
        if changed {
            cx.notify();
        }
    }

    pub fn clear_hovered_rail_pinned_app(&mut self, cx: &mut Context<Self>) {
        if self.hovered_rail_pinned_app.take().is_some() {
            cx.notify();
        }
    }

    pub fn clear_pinned_app_binding(&mut self, app_id: &str, cx: &mut Context<Self>) {
        let mut dirty_ids = Vec::new();
        for tab in &mut self.browser_tabs {
            if tab.pinned_app_id.as_deref() == Some(app_id) {
                tab.pinned_app_id = None;
                dirty_ids.push(tab.id);
            }
        }
        let mut changed = !dirty_ids.is_empty();
        for tid in dirty_ids {
            self.schedule_debounced_tab_persist(tid, cx);
        }
        if self
            .hovered_rail_pinned_app
            .as_ref()
            .is_some_and(|h| h.app_id == app_id)
        {
            self.hovered_rail_pinned_app = None;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
}
