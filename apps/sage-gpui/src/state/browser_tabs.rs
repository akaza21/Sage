//! Per-project browser tab registry, single serial bounded SQLite writer (`Y8`),
//! atomic single-valued active-tab restore (`L6`/`Y4`), URL deduplication (`P3-13`),
//! secret-bearing query/fragment stripping (`W9`), and audio/unload state (`BP-0`, `BP-1`, `W7`).

mod pinned;

use gpui::Context;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};
use crate::browser::validate_and_normalize_url;

use super::browser_tab_writer::PersistOp;
use super::{BrowserTabMeta, BrowserTabMetaPatch, RightPaneLens, WorkbenchState};

fn normalize_url_key(raw: &str) -> String {
    validate_and_normalize_url(raw).map_or_else(|_| raw.trim().to_owned(), |u| u.to_string())
}

impl WorkbenchState {
    pub(crate) fn spawn_delete_browser_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.remove(&id);
        self.sync_desktop_browser_tab_closed(id);
        if self.active_host_id().is_local() {
            self.send_tab_op(PersistOp::Delete(id), Some(cx));
        }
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
                changed |= tab.is_active != want;
                tab.is_active = want;
            }
        }
        if changed && self.active_host_id().is_local() {
            self.send_tab_op(PersistOp::SetActive(active_pid, active_tab_id), Some(cx));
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

    pub fn browser_tab_meta(&self, id: u64) -> Option<&BrowserTabMeta> {
        self.browser_tabs.iter().find(|t| t.id == id)
    }
    pub(crate) fn take_pending_browser_unloads(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.async_refresh.pending_browser_unloads)
    }
    pub(crate) fn take_pending_browser_popup(
        &mut self,
        id: u64,
    ) -> Option<crate::browser::AdoptedPopupHandle> {
        self.async_refresh.pending_browser_popups.remove(&id)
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
        let host_id = self.active_host_id();
        if !self.projects.is_empty() && self.pruned_project_tabs_hosts.insert(host_id) {
            let valid: Vec<String> = self.all_chat_containers().map(|p| p.id.clone()).collect();
            let before = self.browser_tabs.len();
            self.browser_tabs.retain(|t| {
                t.project_id
                    .as_deref()
                    .is_none_or(|p| valid.iter().any(|v| v == p))
            });
            if self.browser_tabs.len() != before && host_id.is_local() {
                self.send_tab_op(PersistOp::PruneMissing(valid), None);
            }
        }
        let pid = self.active_project.as_ref().map(|p| p.id.as_str());
        let (mut ids, mut saved_active) = (Vec::new(), None);
        for t in self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id.as_deref() == pid)
        {
            ids.push(t.id);
            if t.is_active && saved_active.is_none() {
                saved_active = Some(t.id);
            }
        }
        self.right_pane_tabs
            .retain(|l| !matches!(l, RightPaneLens::Browser(_)));
        self.right_pane_tabs
            .extend(ids.iter().copied().map(RightPaneLens::Browser));
        match self.right_pane_lens {
            RightPaneLens::Browser(cur) if !ids.contains(&cur) => {
                self.right_pane_lens = saved_active
                    .or_else(|| ids.last().copied())
                    .map(RightPaneLens::Browser)
                    .or_else(|| self.right_pane_tabs.last().copied())
                    .unwrap_or(RightPaneLens::NewTab);
            }
            RightPaneLens::NewTab if saved_active.is_some() => {
                self.right_pane_lens = RightPaneLens::Browser(saved_active.unwrap_or_default());
            }
            _ => {}
        }
    }

    pub fn open_new_browser_tab(
        &mut self,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let pid = self.active_project.as_ref().map(|p| p.id.clone());
        self.open_new_browser_tab_in_project(pid, url, cx)
    }

    /// Opens a browser tab scoped to an explicit `project_id` (popups stay in opener's project — `P3-2`).
    pub fn open_new_browser_tab_in_project(
        &mut self,
        project_id: Option<String>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.open_browser_tab_after(None, project_id, url, cx)
    }

    /// Saves non-browser right-pane tabs (`Files`, `Changes`, `Artifacts`, `Terminal`) for
    /// `prev_chat_id` in LRU order (cap 64), never saving `NewTab` as a forced active override
    /// over project browser tabs (`S-030`, `N-001`, `W56-P3-16`).
    pub(super) fn save_right_pane_tabs_for_chat(&mut self, prev_chat_id: Option<&str>) {
        let Some(prev) = prev_chat_id else {
            return;
        };
        let scoped: Vec<RightPaneLens> = self
            .right_pane_tabs
            .iter()
            .copied()
            .filter(|l| !matches!(l, RightPaneLens::Browser(_) | RightPaneLens::NewTab))
            .collect();
        let active = (!matches!(
            self.right_pane_lens,
            RightPaneLens::Browser(_) | RightPaneLens::NewTab
        ))
        .then_some(self.right_pane_lens);
        self.right_pane_tabs_by_chat.retain(|(id, _, _)| id != prev);
        if self.right_pane_tabs_by_chat.len() >= 64 {
            self.right_pane_tabs_by_chat.remove(0);
        }
        self.right_pane_tabs_by_chat
            .push((prev.to_owned(), scoped, active));
    }

    /// Restores saved per-chat non-browser tabs for `next_chat_id` while preserving project-scoped
    /// browser tabs and keeping the active browser tab intact (`S-030`, `N-001`, `W56-P3-16`).
    pub(super) fn restore_right_pane_tabs_for_chat(&mut self, next_chat_id: Option<&str>) {
        let browser_tabs: Vec<RightPaneLens> = self
            .right_pane_tabs
            .iter()
            .copied()
            .filter(|l| matches!(l, RightPaneLens::Browser(_)))
            .collect();
        let (restored, restored_active) = next_chat_id
            .and_then(|cid| {
                let pos = self
                    .right_pane_tabs_by_chat
                    .iter()
                    .position(|(id, _, _)| id == cid)?;
                let entry = self.right_pane_tabs_by_chat.remove(pos);
                let out = (entry.1.clone(), entry.2);
                self.right_pane_tabs_by_chat.push(entry);
                Some(out)
            })
            .unwrap_or_default();
        self.right_pane_tabs = restored;
        self.right_pane_tabs.extend(browser_tabs);
        if let Some(lens) = restored_active
            && self.right_pane_tabs.contains(&lens)
        {
            self.right_pane_lens = lens;
        } else if !matches!(self.right_pane_lens, RightPaneLens::Browser(id) if self.right_pane_tabs.contains(&RightPaneLens::Browser(id)))
        {
            self.right_pane_lens = self
                .right_pane_tabs
                .last()
                .copied()
                .unwrap_or(RightPaneLens::NewTab);
        }
    }

    /// Saves `prev_chat_id` and restores `next_chat_id` for same-project chat switches (`S-030`).
    pub(super) fn sync_right_pane_tabs_for_chat(
        &mut self,
        prev_chat_id: Option<&str>,
        next_chat_id: Option<&str>,
    ) {
        if prev_chat_id == next_chat_id {
            return;
        }
        self.save_right_pane_tabs_for_chat(prev_chat_id);
        self.restore_right_pane_tabs_for_chat(next_chat_id);
    }

    /// Opens a browser tab optionally placed right after `after_tab_id` (`EE6`).
    pub fn open_browser_tab_after(
        &mut self,
        after_tab_id: Option<u64>,
        project_id: Option<String>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.insert_browser_tab_internal(after_tab_id, project_id, url, None, true, cx)
    }

    /// Opens a browser tab in the background right after `after_tab_id` without switching focus (`S-008`).
    pub fn open_browser_tab_background_after(
        &mut self,
        after_tab_id: Option<u64>,
        project_id: Option<String>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.insert_browser_tab_internal(after_tab_id, project_id, url, None, false, cx)
    }

    /// Adopts a live Chromium popup target as its own tab right after its opener (`EE6`).
    pub(crate) fn open_popup_browser_tab_after(
        &mut self,
        opener_tab_id: Option<u64>,
        project_id: Option<String>,
        handle: crate::browser::AdoptedPopupHandle,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let initial_url = handle.initial_url();
        self.insert_browser_tab_internal(
            opener_tab_id,
            project_id,
            initial_url,
            Some(handle),
            true,
            cx,
        )
    }

    fn insert_browser_tab_internal(
        &mut self,
        after_tab_id: Option<u64>,
        project_id: Option<String>,
        url: Option<String>,
        popup: Option<crate::browser::AdoptedPopupHandle>,
        activate: bool,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let count = self
            .browser_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .count();
        if count >= MAX_BROWSER_TABS_PER_PROJECT {
            self.push_toast(
                format!("Too many browser tabs in this project ({MAX_BROWSER_TABS_PER_PROJECT} max). Close a tab to open another."),
                false,
            );
            cx.notify();
            return None;
        }
        let id = self.next_browser_tab_id.max(1);
        self.next_browser_tab_id = id.saturating_add(1);
        let active = project_id.as_deref() == self.active_project.as_ref().map(|p| p.id.as_str());
        let meta = BrowserTabMeta {
            id,
            project_id,
            url: url.clone(),
            lifecycle_state: BrowserTabState::Unloaded,
            ..Default::default()
        };
        if let Some(pos) =
            after_tab_id.and_then(|aid| self.browser_tabs.iter().position(|t| t.id == aid))
        {
            self.browser_tabs.insert(pos + 1, meta);
        } else {
            self.browser_tabs.push(meta);
        }
        let is_popup = popup.is_some();
        if let Some(handle) = popup {
            if self.async_refresh.pending_browser_popups.len() >= MAX_BROWSER_TABS_PER_PROJECT
                && let Some(&first) = self.async_refresh.pending_browser_popups.keys().next()
            {
                self.async_refresh.pending_browser_popups.remove(&first);
            }
            self.async_refresh.pending_browser_popups.insert(id, handle);
        } else if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_PROJECT {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u.clone()));
            if self.active_host_id().is_remote() {
                self.sync_desktop_browser_tab_attach(id, &u);
            }
        }
        if self.active_host_id().is_local()
            && let Some(row) = self.persisted_row_for(id)
        {
            self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
        }
        if active {
            if let Some(pos) = after_tab_id.and_then(|aid| {
                self.right_pane_tabs
                    .iter()
                    .position(|l| *l == RightPaneLens::Browser(aid))
            }) {
                self.right_pane_tabs
                    .insert(pos + 1, RightPaneLens::Browser(id));
            } else if !activate && !self.right_pane_tabs.contains(&RightPaneLens::Browser(id)) {
                self.right_pane_tabs.push(RightPaneLens::Browser(id));
            }
            if activate && is_popup {
                self.prepare_right_pane_lens(RightPaneLens::Browser(id), cx);
            } else if activate {
                self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
            } else {
                cx.notify();
            }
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
        let key = match validate_and_normalize_url(&url) {
            Ok(parsed) => parsed.to_string(),
            Err(err) => {
                self.push_toast(err, true);
                cx.notify();
                return None;
            }
        };
        let pid = self.active_project.as_ref().map(|p| p.id.as_str());
        if let Some(id) = self.browser_tabs.iter().find_map(|t| {
            (t.project_id.as_deref() == pid
                && t.url
                    .as_deref()
                    .is_some_and(|u| normalize_url_key(u) == key))
            .then_some(t.id)
        }) {
            self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
            return Some(id);
        }
        self.open_new_browser_tab(Some(key), cx)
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
        let (mut changed, mut durable, mut nav_url) = (false, false, None);
        if let Some(u) = patch
            .url
            .filter(|u| meta.url.as_deref() != Some(u.as_str()))
        {
            meta.url = Some(u.clone());
            nav_url = Some(u);
            durable = true;
        }
        if let Some(next_pin) = patch.pinned_app_id
            && meta.pinned_app_id != next_pin
        {
            meta.pinned_app_id = next_pin;
            durable = true;
        }
        if let Some(t) = patch
            .title
            .filter(|t| !t.trim().is_empty() && meta.title.as_deref() != Some(t.as_str()))
        {
            meta.title = Some(t);
            durable = true;
        }
        for (slot, val) in [
            (&mut meta.audible, patch.audible),
            (&mut meta.loading, patch.loading),
        ] {
            if let Some(v) = val.filter(|&v| *slot != v) {
                *slot = v;
                changed = true;
            }
        }
        if let Some(m) = patch.muted.filter(|&m| meta.muted != m) {
            meta.muted = m;
            meta.audible &= !m;
            changed = true;
        }
        if let Some(st) = patch.lifecycle_state.filter(|&s| meta.lifecycle_state != s) {
            meta.lifecycle_state = st;
            changed = true;
        }
        if let Some(url) = nav_url {
            self.sync_desktop_browser_tab_navigated(id, &url);
        }
        if durable && self.active_host_id().is_local() {
            self.schedule_debounced_tab_persist(id, cx);
        }
        if changed || durable {
            cx.notify();
        }
    }
}
