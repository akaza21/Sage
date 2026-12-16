//! Per-project browser tab registry, single serial bounded SQLite writer (`Y8`),
//! atomic single-valued active-tab restore (`L6`/`Y4`), URL deduplication (`P3-13`),
//! secret-bearing query/fragment stripping (`W9`), and audio/unload state (`BP-0`, `BP-1`, `W7`).

use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::Context;
use sage_workbench_store::PersistedBrowserTab;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};
use crate::browser::{
    MAX_URL_BYTES, sanitize_url_for_persistence as clean_url, validate_and_normalize_url,
};
use crate::runtime::BackendRuntime;

use super::{BrowserTabMeta, BrowserTabMetaPatch, RightPaneLens, WorkbenchState};

const TAB_PERSIST_DEBOUNCE: Duration = Duration::from_secs(1);
const TAB_PERSIST_MAX_WAIT: Duration = Duration::from_secs(5);
const TAB_WRITER_QUEUE_CAP: usize = 64;
const TAB_WRITER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
const CAP_TOAST: &str = "Browser tab storage limit (512) reached; close old tabs to save new ones.";

enum PersistOp {
    Upsert(PersistedBrowserTab),
    Delete(u64),
    SetActive(Option<String>, Option<u64>),
    PruneMissing(Vec<String>),
    Flush(mpsc::SyncSender<bool>),
}

/// Single ordered bounded background writer for `browser_tabs` (`Y8`).
pub(super) struct BrowserTabWriter {
    tx: mpsc::SyncSender<PersistOp>,
}

impl BrowserTabWriter {
    fn start(rt: BackendRuntime) -> Self {
        let (tx, rx) = mpsc::sync_channel::<PersistOp>(TAB_WRITER_QUEUE_CAP);
        let _ = std::thread::Builder::new()
            .name("sage-browser-tabs-db".to_owned())
            .spawn(move || {
                let mut cap_hit = false;
                while let Ok(op) = rx.recv() {
                    match op {
                        PersistOp::Upsert(r) => {
                            cap_hit |= matches!(rt.settings().upsert_browser_tab(&r), Ok(false));
                        }
                        PersistOp::Delete(id) => {
                            let _ = rt.settings().delete_browser_tab(id);
                        }
                        PersistOp::SetActive(pid, tid) => {
                            let _ = rt.settings().set_active_browser_tab(pid.as_deref(), tid);
                        }
                        PersistOp::PruneMissing(v) => {
                            let _ = rt.settings().prune_browser_tabs_for_missing_projects(&v);
                        }
                        PersistOp::Flush(ack) => {
                            let _ = ack.send(std::mem::take(&mut cap_hit));
                        }
                    }
                }
            });
        Self { tx }
    }

    fn flush_sync(&self) -> bool {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx.send(PersistOp::Flush(tx)).is_ok()
            && rx.recv_timeout(TAB_WRITER_FLUSH_TIMEOUT).unwrap_or(false)
    }
}

fn normalize_url_key(raw: &str) -> String {
    validate_and_normalize_url(raw).map_or_else(|_| raw.trim().to_owned(), |u| u.to_string())
}

impl WorkbenchState {
    fn writer_tx(&mut self) -> mpsc::SyncSender<PersistOp> {
        let rt = self.runtime.clone();
        self.async_refresh
            .browser_tab_writer
            .get_or_insert_with(|| BrowserTabWriter::start(rt))
            .tx
            .clone()
    }

    fn send_tab_op(&mut self, op: PersistOp) {
        let _ = self.writer_tx().send(op);
    }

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
            position,
            is_active: target.is_active,
        })
    }

    fn drain_dirty_rows(&mut self) -> Vec<PersistedBrowserTab> {
        self.async_refresh.browser_tab_persist_task = None;
        self.async_refresh.browser_tab_persist_first_dirty = None;
        let ids: Vec<u64> = self.async_refresh.dirty_browser_tab_ids.drain().collect();
        ids.into_iter()
            .filter_map(|t| self.persisted_row_for(t))
            .collect()
    }

    fn enqueue_dirty_upserts(&mut self, cx: &mut Context<Self>) {
        let rows = self.drain_dirty_rows();
        if rows.is_empty() {
            return;
        }
        let writer_tx = self.writer_tx();
        for row in rows {
            let _ = writer_tx.send(PersistOp::Upsert(row));
        }
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let _ = writer_tx.send(PersistOp::Flush(ack_tx));
        cx.spawn(async move |this, cx| {
            let cap_hit = cx
                .background_executor()
                .spawn(async move {
                    ack_rx
                        .recv_timeout(TAB_WRITER_FLUSH_TIMEOUT)
                        .unwrap_or(false)
                })
                .await;
            if cap_hit {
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
        let now = Instant::now();
        let first = *self
            .async_refresh
            .browser_tab_persist_first_dirty
            .get_or_insert(now);
        // Y8 (P2-7): cap trailing debounce with a 5 s max-wait so frequently updating titles save.
        let elapsed = now.saturating_duration_since(first);
        if elapsed >= TAB_PERSIST_MAX_WAIT {
            self.enqueue_dirty_upserts(cx);
            return;
        }
        let wait = TAB_PERSIST_DEBOUNCE.min(TAB_PERSIST_MAX_WAIT.saturating_sub(elapsed));
        self.async_refresh.browser_tab_persist_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| s.enqueue_dirty_upserts(cx));
        }));
    }

    pub(crate) fn spawn_delete_browser_tab(&mut self, id: u64, _cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.remove(&id);
        self.send_tab_op(PersistOp::Delete(id));
    }

    pub(crate) fn update_active_browser_tab_marker(
        &mut self,
        active_tab_id: Option<u64>,
        _cx: &mut Context<Self>,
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
        if changed {
            self.send_tab_op(PersistOp::SetActive(active_pid, active_tab_id));
        }
    }

    /// Flushes all debounced upserts and waits for the serial DB writer to drain every queued
    /// upsert, delete, and active-tab marker before app exit (`Y8`).
    pub fn flush_browser_tab_persistence(&mut self) {
        let rows = self.drain_dirty_rows();
        if let Some(writer) = &self.async_refresh.browser_tab_writer {
            for row in rows {
                let _ = writer.tx.send(PersistOp::Upsert(row));
            }
            let _ = writer.flush_sync();
        } else {
            for row in rows {
                let _ = self.runtime.settings().upsert_browser_tab(&row);
            }
        }
    }

    pub(crate) fn mark_browser_tab_unloaded(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.async_refresh.pending_browser_unloads.contains(&id) {
            self.async_refresh.pending_browser_unloads.push(id);
        }
        if let Some(meta) = self.browser_tabs.iter_mut().find(|t| t.id == id) {
            (meta.lifecycle_state, meta.audible, meta.loading) =
                (BrowserTabState::Unloaded, false, false);
        }
        cx.notify();
    }

    pub(crate) fn take_pending_browser_unloads(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.async_refresh.pending_browser_unloads)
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
                self.send_tab_op(PersistOp::PruneMissing(valid));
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
            RightPaneLens::NewTab => {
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
        // Y4 (P2-3): insert with `is_active: false`; `open_right_pane_lens` sets `is_active=1`
        // atomically in SQLite right after this queued `Upsert` lands.
        self.browser_tabs.push(BrowserTabMeta {
            id,
            project_id,
            url: url.clone(),
            title: None,
            lifecycle_state: BrowserTabState::Unloaded,
            audible: false,
            muted: false,
            loading: false,
            is_active: false,
        });
        if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_PROJECT {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u));
        }
        if let Some(row) = self.persisted_row_for(id) {
            self.send_tab_op(PersistOp::Upsert(row));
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
        if let Some(id) = self.browser_tabs.iter().find_map(|t| {
            (t.project_id.as_deref() == active_pid
                && t.url
                    .as_deref()
                    .is_some_and(|u| normalize_url_key(u) == target_key))
            .then_some(t.id)
        }) {
            self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
            return Some(id);
        }
        self.open_new_browser_tab(Some(url), cx)
    }

    pub fn browser_tab_meta(&self, id: u64) -> Option<&BrowserTabMeta> {
        self.browser_tabs.iter().find(|t| t.id == id)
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
        if let Some(u) = patch
            .url
            .filter(|u| meta.url.as_deref() != Some(u.as_str()))
        {
            (meta.url, changed, durable) = (Some(u), true, true);
        }
        if let Some(t) = patch
            .title
            .filter(|t| !t.trim().is_empty() && meta.title.as_deref() != Some(t.as_str()))
        {
            (meta.title, changed, durable) = (Some(t), true, true);
        }
        if let Some(aud) = patch.audible.filter(|&a| meta.audible != a) {
            (meta.audible, changed) = (aud, true);
        }
        if let Some(m) = patch.muted.filter(|&m| meta.muted != m) {
            (meta.muted, meta.audible, changed) = (m, meta.audible && !m, true);
        }
        if let Some(st) = patch.lifecycle_state.filter(|&s| meta.lifecycle_state != s) {
            (meta.lifecycle_state, changed) = (st, true);
        }
        if let Some(ld) = patch.loading.filter(|&l| meta.loading != l) {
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
