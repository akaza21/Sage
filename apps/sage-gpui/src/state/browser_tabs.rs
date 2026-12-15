//! Per-project browser tab registry, SQLite persistence, URL deduplication, and audio state
//! (`BP-0`, `BP-1`, `d1`, `d2`).

use gpui::Context;
use sage_workbench_store::PersistedBrowserTab;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};

use super::{BrowserTabMeta, RightPaneLens, WorkbenchState};

fn normalize_url_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(parsed) = url::Url::parse(trimmed) {
        return parsed.to_string();
    }
    trimmed.to_owned()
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
                }
            })
            .collect();
        self.next_browser_tab_id = max_id.saturating_add(1).max(1);
    }

    pub(crate) fn persist_browser_tabs(&self) {
        let mut by_proj_pos: std::collections::HashMap<Option<&str>, usize> =
            std::collections::HashMap::new();
        let rows: Vec<PersistedBrowserTab> = self
            .browser_tabs
            .iter()
            .map(|t| {
                let pos = by_proj_pos.entry(t.project_id.as_deref()).or_insert(0);
                let position = *pos;
                *pos += 1;
                PersistedBrowserTab {
                    id: t.id,
                    project_id: t.project_id.clone(),
                    url: t.url.clone(),
                    title: t.title.clone(),
                    history: t.history.clone(),
                    history_cursor: t.history_cursor,
                    position,
                }
            })
            .collect();
        let _ = self.runtime.settings().save_browser_tabs(&rows);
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

    /// Rebuilds the right pane's visible `RightPaneLens::Browser(_)` entries when the active
    /// project changes, hiding other projects' tabs without destroying their state (`d1`).
    pub fn sync_right_pane_browser_tabs_for_active_project(&mut self) {
        let active_pid = self.active_project.as_ref().map(|p| p.id.as_str());
        let project_tab_ids: Vec<u64> = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id.as_deref() == active_pid)
            .map(|t| t.id)
            .collect();
        self.right_pane_tabs
            .retain(|lens| !matches!(lens, RightPaneLens::Browser(_)));
        for &id in &project_tab_ids {
            self.right_pane_tabs.push(RightPaneLens::Browser(id));
        }
        if let RightPaneLens::Browser(cur) = self.right_pane_lens
            && !project_tab_ids.contains(&cur)
        {
            self.right_pane_lens = project_tab_ids
                .last()
                .copied()
                .map(RightPaneLens::Browser)
                .or_else(|| self.right_pane_tabs.last().copied())
                .unwrap_or(RightPaneLens::NewTab);
        }
    }

    /// Opens a fresh independent browser tab scoped to the active project (`BP-0`, `d1`).
    /// No visible tab quota; enforces only the hidden 100-tab per-project safety ceiling.
    pub fn open_new_browser_tab(
        &mut self,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let project_id = self.active_project.as_ref().map(|p| p.id.clone());
        let project_count = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .count();
        if project_count >= MAX_BROWSER_TABS_PER_PROJECT {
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
        let initial_history = url.clone().into_iter().collect::<Vec<_>>();
        let initial_cursor = (!initial_history.is_empty()).then_some(0);
        self.browser_tabs.push(BrowserTabMeta {
            id,
            project_id,
            url: url.clone(),
            title: None,
            history: initial_history,
            history_cursor: initial_cursor,
            lifecycle_state: BrowserTabState::Unloaded,
            audible: false,
            muted: false,
            loading: false,
        });
        if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_PROJECT {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u));
        }
        self.persist_browser_tabs();
        self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
        Some(id)
    }

    /// Focuses an existing browser tab in the active project with the same normalized URL,
    /// or opens a new tab when none matches (`BP-1` chat/PR/terminal link routing).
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
        self.apply_browser_tab_patch(
            id,
            BrowserTabMetaPatch {
                url,
                title,
                lifecycle_state,
                ..Default::default()
            },
            cx,
        );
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
        let mut changed = false;
        let mut durable_changed = false;
        if let Some(u) = patch.url
            && meta.url.as_deref() != Some(u.as_str())
        {
            meta.url = Some(u);
            changed = true;
            durable_changed = true;
        }
        if let Some(t) = patch.title
            && !t.trim().is_empty()
            && meta.title.as_deref() != Some(t.as_str())
        {
            meta.title = Some(t);
            changed = true;
            durable_changed = true;
        }
        if let Some((entries, cursor)) = patch.history
            && (meta.history != entries || meta.history_cursor != cursor)
        {
            meta.history = entries;
            meta.history_cursor = cursor;
            changed = true;
            durable_changed = true;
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
            meta.muted = m;
            if m {
                meta.audible = false;
            }
            changed = true;
        }
        if let Some(st) = patch.lifecycle_state
            && meta.lifecycle_state != st
        {
            meta.lifecycle_state = st;
            changed = true;
        }
        if let Some(ld) = patch.loading
            && meta.loading != ld
        {
            meta.loading = ld;
            changed = true;
        }
        if durable_changed {
            self.persist_browser_tabs();
        }
        if changed {
            cx.notify();
        }
    }
}
