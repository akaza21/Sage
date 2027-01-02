//! Per-chat browser tab registry, single serial bounded SQLite writer (`Y8`),
//! atomic single-valued active-tab restore (`L6`/`Y4`), URL deduplication (`P3-13`),
//! secret-bearing query/fragment stripping (`W9`), and audio/unload state (`BP-0`, `BP-1`, `W7`).

mod chat_tabs;
mod pinned;

use gpui::Context;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS, MAX_BROWSER_TABS_PER_CHAT};
use crate::browser::validate_and_normalize_url;

pub(super) use chat_tabs::ChatRightPaneTabs;

use super::browser_tab_writer::{PersistOp, TabOwner};
use super::{BrowserTabMeta, BrowserTabMetaPatch, RightPaneLens, WorkbenchState};

fn normalize_url_key(raw: &str) -> String {
    validate_and_normalize_url(raw).map_or_else(|_| raw.trim().to_owned(), |u| u.to_string())
}

impl BrowserTabMeta {
    fn belongs_to(&self, (project_id, chat_id): &TabOwner) -> bool {
        self.chat_id == *chat_id && (chat_id.is_some() || self.project_id == *project_id)
    }
}

impl WorkbenchState {
    fn open_tab_owner(&self) -> TabOwner {
        let project_id = self.active_project.as_ref().map(|p| p.id.clone());
        (project_id, self.active_chat_id.clone())
    }

    pub(crate) fn update_active_browser_tab_marker(
        &mut self,
        active_tab_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let owner = self.open_tab_owner();
        let mut changed = false;
        for tab in &mut self.browser_tabs {
            if tab.belongs_to(&owner) {
                let want = Some(tab.id) == active_tab_id;
                changed |= tab.is_active != want;
                tab.is_active = want;
            }
        }
        if changed && self.active_host_id().is_local() {
            self.send_tab_op(PersistOp::SetActive(owner, active_tab_id), Some(cx));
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
    pub fn take_pending_browser_unloads(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.async_refresh.pending_browser_unloads)
    }
    pub fn take_pending_browser_popup(
        &mut self,
        id: u64,
    ) -> Option<crate::browser::AdoptedPopupHandle> {
        self.async_refresh.pending_browser_popups.remove(&id)
    }
    pub fn open_chat_browser_tabs(&self) -> impl Iterator<Item = &BrowserTabMeta> {
        let owner = self.open_tab_owner();
        self.browser_tabs
            .iter()
            .filter(move |t| t.belongs_to(&owner))
    }

    pub(super) fn drop_browser_tabs(&mut self, ids: Vec<u64>, cx: &mut Context<Self>) {
        self.browser_tabs.retain(|t| !ids.contains(&t.id));
        self.pending_browser_navs.retain(|(t, _)| !ids.contains(t));
        for id in &ids {
            self.async_refresh.pending_browser_popups.remove(id);
            self.async_refresh.dirty_browser_tab_ids.remove(id);
            self.sync_desktop_browser_tab_closed(*id);
        }
        if self.active_host_id().is_local() {
            self.send_tab_op(PersistOp::DeleteBatch(ids), Some(cx));
        }
    }

    pub fn open_new_browser_tab(
        &mut self,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.open_browser_tab_after(None, url, cx)
    }

    pub fn open_browser_tab_after(
        &mut self,
        opener_tab_id: Option<u64>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.insert_browser_tab_internal(opener_tab_id, None, url, None, true, cx)
    }

    pub fn open_new_browser_tab_for_chat(
        &mut self,
        project_id: Option<String>,
        chat_id: Option<String>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.insert_browser_tab_internal(None, Some((project_id, chat_id)), url, None, true, cx)
    }

    pub fn open_browser_tab_background_after(
        &mut self,
        opener_tab_id: Option<u64>,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.insert_browser_tab_internal(opener_tab_id, None, url, None, false, cx)
    }

    /// Adopts a live Chromium popup target as its own tab right after its opener (`EE6`).
    pub(crate) fn open_popup_browser_tab_after(
        &mut self,
        opener_tab_id: Option<u64>,
        handle: crate::browser::AdoptedPopupHandle,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let initial_url = handle.initial_url();
        self.insert_browser_tab_internal(opener_tab_id, None, initial_url, Some(handle), true, cx)
    }

    fn insert_browser_tab_internal(
        &mut self,
        after_tab_id: Option<u64>,
        owner_override: Option<TabOwner>,
        url: Option<String>,
        popup: Option<crate::browser::AdoptedPopupHandle>,
        activate: bool,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let shown = self.open_tab_owner();
        let owner = owner_override.unwrap_or_else(|| {
            after_tab_id
                .and_then(|id| self.browser_tab_meta(id))
                .map_or_else(
                    || shown.clone(),
                    |t| (t.project_id.clone(), t.chat_id.clone()),
                )
        });
        let count = (self.browser_tabs.iter())
            .filter(|t| t.belongs_to(&owner))
            .count();
        if count >= MAX_BROWSER_TABS_PER_CHAT {
            self.push_toast(
                format!("Too many browser tabs in this chat ({MAX_BROWSER_TABS_PER_CHAT} max). Close a tab to open another."),
                false,
            );
            cx.notify();
            return None;
        }
        if self.browser_tabs.len() >= MAX_BROWSER_TABS
            && let Some(oldest) = (self.browser_tabs.iter())
                .filter(|t| !t.belongs_to(&owner) && !t.belongs_to(&shown))
                .min_by_key(|t| (t.pinned_app_id.is_some(), t.id))
                .map(|t| t.id)
        {
            self.drop_browser_tabs(vec![oldest], cx);
        }
        let id = self.next_browser_tab_id.max(1);
        self.next_browser_tab_id = id.saturating_add(1);
        let active = owner == shown;
        let (project_id, chat_id) = owner;
        let meta = BrowserTabMeta {
            id,
            project_id,
            chat_id,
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
            if self.async_refresh.pending_browser_popups.len() >= MAX_BROWSER_TABS_PER_CHAT
                && let Some(&first) = self.async_refresh.pending_browser_popups.keys().next()
            {
                self.async_refresh.pending_browser_popups.remove(&first);
            }
            self.async_refresh.pending_browser_popups.insert(id, handle);
        } else if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_CHAT {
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
                self.push_toast(err.public_message(), true);
                cx.notify();
                return None;
            }
        };
        let same_page = |t: &&BrowserTabMeta| {
            (t.url.as_deref()).is_some_and(|url| normalize_url_key(url) == key)
        };
        let open = self.open_chat_browser_tabs().find(same_page).map(|t| t.id);
        if let Some(id) = open {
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
