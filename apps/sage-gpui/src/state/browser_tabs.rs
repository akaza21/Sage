//! Per-project browser tab registry, debounced off-thread SQLite per-row persistence,
//! active-tab restore (`L6`), URL deduplication (`P3-13`), secret-bearing query/fragment
//! stripping (`W9`), and audio/unload state (`BP-0`, `BP-1`, `W7`).

use std::time::Duration;

use gpui::Context;
use sage_workbench_store::PersistedBrowserTab;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};
use crate::browser::{
    MAX_URL_BYTES, sanitize_url_for_persistence as clean_url, validate_and_normalize_url,
};

use super::{BrowserTabMeta, RightPaneLens, WorkbenchState};

const TAB_PERSIST_DEBOUNCE: Duration = Duration::from_secs(1);
const CAP_TOAST: &str = "Browser tab storage limit (512) reached; close old tabs to save new ones.";

fn normalize_url_key(raw: &str) -> String {
    validate_and_normalize_url(raw)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| raw.trim().to_owned())
}

#[derive(Default)]
pub struct BrowserTabMetaPatch {
    pub url: Option<String>,
    pub title: Option<String>,
    pub history: Option<(Vec<String>, Option<usize>)>,
    pub audible: Option<bool>,
    pub muted: Option<bool>,
    pub loading: Option<bool>,
    pub lifecycle_state: Option<BrowserTabState>,
}

impl WorkbenchState {
    pub(super) fn load_persisted_browser_tabs(&mut self) {
        let Ok(rows) = self.runtime.settings().load_browser_tabs() else {
            return;
        };
        let mut max_id = 0u64;
        self.browser_tabs = rows
            .into_iter()
            .map(|r| {
                max_id = max_id.max(r.id);
                BrowserTabMeta {
                    id: r.id,
                    project_id: r.project_id,
                    url: r.url,
                    title: r.title,
                    history: r.history,
                    history_cursor: r.history_cursor,
                    lifecycle_state: BrowserTabState::Unloaded,
                    audible: false,
                    muted: false,
                    loading: false,
                    is_active: r.is_active,
                }
            })
            .collect();
        self.next_browser_tab_id = max_id.saturating_add(1).max(1);
    }

    fn persisted_row_for(&self, id: u64) -> Option<PersistedBrowserTab> {
        let target = self.browser_tabs.iter().find(|t| t.id == id)?;
        let position = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id == target.project_id)
            .position(|t| t.id == id)
            .unwrap_or(0);
        Some(PersistedBrowserTab {
            id: target.id,
            project_id: target.project_id.clone(),
            url: target.url.as_deref().map(|u| clean_url(u, MAX_URL_BYTES)),
            title: target.title.clone(),
            history: target
                .history
                .iter()
                .map(|u| clean_url(u, MAX_URL_BYTES))
                .collect(),
            history_cursor: target.history_cursor,
            position,
            is_active: target.is_active,
        })
    }

    fn spawn_upsert_rows(&self, rows: Vec<PersistedBrowserTab>, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let dropped = cx
                .background_executor()
                .spawn(async move {
                    rows.iter()
                        .any(|r| matches!(rt.settings().upsert_browser_tab(r), Ok(false)))
                })
                .await;
            if dropped {
                let _ = this.update(cx, |s, cx| {
                    s.push_toast(CAP_TOAST, false);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn schedule_debounced_tab_persist(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.insert(id);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TAB_PERSIST_DEBOUNCE).await;
            let _ = this.update(cx, |s, cx| {
                s.async_refresh.browser_tab_persist_task = None;
                let ids: Vec<u64> = s.async_refresh.dirty_browser_tab_ids.drain().collect();
                let rows: Vec<_> = ids
                    .into_iter()
                    .filter_map(|t| s.persisted_row_for(t))
                    .collect();
                if !rows.is_empty() {
                    s.spawn_upsert_rows(rows, cx);
                }
            });
        });
        self.async_refresh.browser_tab_persist_task = Some(task);
    }

    pub(crate) fn spawn_delete_browser_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.remove(&id);
        let rt = self.runtime.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = rt.settings().delete_browser_tab(id);
            })
            .detach();
    }

    pub(crate) fn update_active_browser_tab_marker(
        &mut self,
        active_tab_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let active_pid = self.active_project.as_ref().map(|p| p.id.clone());
        let mut changed = false;
        for tab in &mut self.browser_tabs {
            if tab.project_id == active_pid {
                let want = Some(tab.id) == active_tab_id;
                if tab.is_active != want {
                    tab.is_active = want;
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
        let rt = self.runtime.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = rt
                    .settings()
                    .set_active_browser_tab(active_pid.as_deref(), active_tab_id);
            })
            .detach();
    }

    pub fn flush_browser_tab_persistence(&mut self) {
        let ids: Vec<u64> = self.async_refresh.dirty_browser_tab_ids.drain().collect();
        self.async_refresh.browser_tab_persist_task = None;
        for tid in ids {
            if let Some(row) = self.persisted_row_for(tid) {
                let _ = self.runtime.settings().upsert_browser_tab(&row);
            }
        }
    }

    pub(crate) fn mark_browser_tab_unloaded(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.async_refresh.pending_browser_unloads.contains(&id) {
            self.async_refresh.pending_browser_unloads.push(id);
        }
        if let Some(meta) = self.browser_tabs.iter_mut().find(|t| t.id == id) {
            meta.lifecycle_state = BrowserTabState::Unloaded;
            meta.audible = false;
            meta.loading = false;
        }
        cx.notify();
    }

    pub(crate) fn take_pending_browser_unloads(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.async_refresh.pending_browser_unloads)
    }

    pub fn active_project_id_key(&self) -> Option<String> {
        self.active_project.as_ref().map(|p| p.id.clone())
    }

    pub fn active_project_browser_tabs(&self) -> Vec<&BrowserTabMeta> {
        let active_pid = self.active_project.as_ref().map(|p| p.id.as_str());
        self.browser_tabs
            .iter()
            .filter(|t| t.project_id.as_deref() == active_pid)
            .collect()
    }

    /// Rebuilds visible `RightPaneLens::Browser(_)` tabs for the active project, restores the
    /// persisted active browser tab (`L6`), and prunes removed projects' tabs (`P3-7`).
    pub fn sync_right_pane_browser_tabs_for_active_project(&mut self) {
        if !self.projects.is_empty() && !self.async_refresh.pruned_removed_project_tabs {
            self.async_refresh.pruned_removed_project_tabs = true;
            let valid: Vec<String> = self.all_chat_containers().map(|p| p.id.clone()).collect();
            let before = self.browser_tabs.len();
            self.browser_tabs.retain(|t| {
                t.project_id
                    .as_deref()
                    .is_none_or(|pid| valid.iter().any(|v| v == pid))
            });
            if self.browser_tabs.len() != before {
                let _ = self
                    .runtime
                    .settings()
                    .prune_browser_tabs_for_missing_projects(&valid);
            }
        }
        let active_pid = self.active_project.as_ref().map(|p| p.id.as_str());
        let project_ids: Vec<u64> = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id.as_deref() == active_pid)
            .map(|t| t.id)
            .collect();
        let saved_active = self
            .browser_tabs
            .iter()
            .find(|t| t.project_id.as_deref() == active_pid && t.is_active)
            .map(|t| t.id);
        self.right_pane_tabs
            .retain(|lens| !matches!(lens, RightPaneLens::Browser(_)));
        self.right_pane_tabs
            .extend(project_ids.iter().copied().map(RightPaneLens::Browser));
        match self.right_pane_lens {
            RightPaneLens::Browser(cur) if !project_ids.contains(&cur) => {
                self.right_pane_lens = saved_active
                    .or_else(|| project_ids.last().copied())
                    .map(RightPaneLens::Browser)
                    .or_else(|| self.right_pane_tabs.last().copied())
                    .unwrap_or(RightPaneLens::NewTab);
            }
            RightPaneLens::NewTab if saved_active.is_some() => {
                if let Some(active_id) = saved_active {
                    self.right_pane_lens = RightPaneLens::Browser(active_id);
                }
            }
            _ => {}
        }
    }

    pub fn open_new_browser_tab(
        &mut self,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let pid = self.active_project_id_key();
        self.open_new_browser_tab_in_project(pid, url, cx)
    }

    /// Opens a browser tab scoped to an explicit `project_id` (popups stay in opener's project — `P3-2`).
    pub fn open_new_browser_tab_in_project(
        &mut self,
        project_id: Option<String>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let count = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .count();
        if count >= MAX_BROWSER_TABS_PER_PROJECT {
            self.push_toast(
                format!(
                    "Too many browser tabs in this project ({MAX_BROWSER_TABS_PER_PROJECT} max). Close a tab to open another."
                ),
                false,
            );
            cx.notify();
            return None;
        }
        let id = self.next_browser_tab_id.max(1);
        self.next_browser_tab_id = id.saturating_add(1);
        let is_active_proj =
            project_id.as_deref() == self.active_project.as_ref().map(|p| p.id.as_str());
        if is_active_proj {
            for t in &mut self.browser_tabs {
                if t.project_id == project_id {
                    t.is_active = false;
                }
            }
        }
        self.browser_tabs.push(BrowserTabMeta {
            id,
            project_id,
            url: url.clone(),
            title: None,
            history: Vec::new(),
            history_cursor: None,
            lifecycle_state: BrowserTabState::Unloaded,
            audible: false,
            muted: false,
            loading: false,
            is_active: is_active_proj,
        });
        if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_PROJECT {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u));
        }
        if let Some(row) = self.persisted_row_for(id) {
            self.spawn_upsert_rows(vec![row], cx);
        }
        if is_active_proj {
            self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
        } else {
            cx.notify();
        }
        Some(id)
    }

    pub fn open_or_focus_browser_url(
        &mut self,
        url: String,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let target_key = normalize_url_key(&url);
        let active_pid = self.active_project.as_ref().map(|p| p.id.as_str());
        if let Some(existing_id) = self.browser_tabs.iter().find_map(|t| {
            (t.project_id.as_deref() == active_pid
                && t.url
                    .as_deref()
                    .is_some_and(|u| normalize_url_key(u) == target_key))
            .then_some(t.id)
        }) {
            self.open_right_pane_lens(RightPaneLens::Browser(existing_id), cx);
            return Some(existing_id);
        }
        self.open_new_browser_tab(Some(url), cx)
    }

    pub fn browser_tab_meta(&self, id: u64) -> Option<&BrowserTabMeta> {
        self.browser_tabs.iter().find(|t| t.id == id)
    }

    pub fn update_browser_tab_meta(
        &mut self,
        id: u64,
        url: Option<String>,
        title: Option<String>,
        lifecycle_state: Option<BrowserTabState>,
        cx: &mut Context<Self>,
    ) {
        let patch = BrowserTabMetaPatch {
            url,
            title,
            lifecycle_state,
            ..Default::default()
        };
        self.apply_browser_tab_patch(id, patch, cx);
    }

    pub fn apply_browser_tab_patch(
        &mut self,
        id: u64,
        patch: BrowserTabMetaPatch,
        cx: &mut Context<Self>,
    ) {
        let Some(meta) = self.browser_tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let (mut changed, mut durable) = (false, false);
        if let Some(u) = patch.url
            && meta.url.as_deref() != Some(u.as_str())
        {
            meta.url = Some(u);
            (changed, durable) = (true, true);
        }
        if let Some(t) = patch.title
            && !t.trim().is_empty()
            && meta.title.as_deref() != Some(t.as_str())
        {
            meta.title = Some(t);
            (changed, durable) = (true, true);
        }
        if let Some((e, c)) = patch.history
            && (meta.history != e || meta.history_cursor != c)
        {
            (meta.history, meta.history_cursor) = (e, c);
            (changed, durable) = (true, true);
        }
        if let Some(aud) = patch.audible
            && meta.audible != aud
        {
            meta.audible = aud;
            changed = true;
        }
        if let Some(m) = patch.muted
            && meta.muted != m
        {
            (meta.muted, meta.audible, changed) = (m, meta.audible && !m, true);
        }
        if let Some(st) = patch.lifecycle_state
            && meta.lifecycle_state != st
        {
            (meta.lifecycle_state, changed) = (st, true);
        }
        if let Some(ld) = patch.loading
            && meta.loading != ld
        {
            (meta.loading, changed) = (ld, true);
        }
        if durable {
            self.schedule_debounced_tab_persist(id, cx);
        }
        if changed {
            cx.notify();
        }
    }
}
