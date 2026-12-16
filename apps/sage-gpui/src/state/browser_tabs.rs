//! Per-project browser tab registry, single serial bounded SQLite writer (`Y8`),
//! atomic single-valued active-tab restore (`L6`/`Y4`), URL deduplication (`P3-13`),
//! secret-bearing query/fragment stripping (`W9`), and audio/unload state (`BP-0`, `BP-1`, `W7`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::time::{Duration, Instant};

use gpui::Context;
use sage_workbench_store::PersistedBrowserTab;

use crate::browser::lifecycle::{BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT};
use crate::browser::validate_and_normalize_url;

use super::browser_tab_writer::{
    BrowserTabWriter, PersistOp, apply_persist_op_sync, build_persisted_row,
    coalesce_overflow_tab_op, hydrate_persisted_browser_tabs,
};
use super::{BrowserTabMeta, BrowserTabMetaPatch, RightPaneLens, WorkbenchState};

const TAB_PERSIST_DEBOUNCE: Duration = Duration::from_secs(1);
const TAB_PERSIST_MAX_WAIT: Duration = Duration::from_secs(5);
const CAP_TOAST: &str = "Browser tab storage limit (512) reached; close old tabs to save new ones.";
const WRITER_STOPPED_TOAST: &str = "Browser tab persistence writer stopped unexpectedly.";

fn normalize_url_key(raw: &str) -> String {
    validate_and_normalize_url(raw).map_or_else(|_| raw.trim().to_owned(), |u| u.to_string())
}

impl WorkbenchState {
    fn writer_handle(&mut self) -> Option<(mpsc::SyncSender<PersistOp>, Arc<AtomicBool>)> {
        if self.async_refresh.browser_tab_writer.is_none() {
            match BrowserTabWriter::start(self.runtime.clone()) {
                Ok(writer) => self.async_refresh.browser_tab_writer = Some(writer),
                Err(err) => {
                    self.push_toast(err, true);
                    return None;
                }
            }
        }
        self.async_refresh
            .browser_tab_writer
            .as_ref()
            .map(|w| (w.tx.clone(), Arc::clone(&w.cap_hit)))
    }

    fn send_tab_op(&mut self, op: PersistOp, cx: Option<&mut Context<Self>>) {
        let Some((tx, cap_hit)) = self.writer_handle() else {
            return;
        };
        if cap_hit.swap(false, Ordering::AcqRel) {
            self.push_toast(CAP_TOAST, false);
        }
        match tx.try_send(op) {
            Ok(()) => {}
            Err(TrySendError::Full(overflow)) => {
                coalesce_overflow_tab_op(
                    overflow,
                    &mut self.async_refresh.dirty_browser_tab_ids,
                    &mut self.async_refresh.pending_browser_tab_ops,
                );
                if let Some(cx) = cx {
                    self.schedule_tab_persist_timer(cx);
                }
            }
            Err(TrySendError::Disconnected(_)) => {
                self.async_refresh.browser_tab_writer = None;
                self.push_toast(WRITER_STOPPED_TOAST, true);
            }
        }
    }

    pub(super) fn load_persisted_browser_tabs(&mut self) {
        let Ok(rows) = self.runtime.settings().load_browser_tabs() else {
            return;
        };
        let (tabs, next_id) = hydrate_persisted_browser_tabs(rows);
        self.browser_tabs = tabs;
        self.next_browser_tab_id = next_id;
    }

    fn persisted_row_for(&self, id: u64) -> Option<PersistedBrowserTab> {
        build_persisted_row(&self.browser_tabs, id)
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
        let has_pending = !self.async_refresh.pending_browser_tab_ops.is_empty();
        if rows.is_empty() && !has_pending {
            return;
        }
        let Some((writer_tx, cap_hit)) = self.writer_handle() else {
            return;
        };
        if cap_hit.swap(false, Ordering::AcqRel) {
            self.push_toast(CAP_TOAST, false);
        }
        while let Some(op) = self.async_refresh.pending_browser_tab_ops.pop_front() {
            match writer_tx.try_send(op) {
                Ok(()) => {}
                Err(TrySendError::Full(back)) => {
                    self.async_refresh.pending_browser_tab_ops.push_front(back);
                    self.async_refresh
                        .dirty_browser_tab_ids
                        .extend(rows.into_iter().map(|r| r.id));
                    self.schedule_tab_persist_timer(cx);
                    return;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.async_refresh.browser_tab_writer = None;
                    self.push_toast(WRITER_STOPPED_TOAST, true);
                    return;
                }
            }
        }
        if rows.is_empty() {
            return;
        }
        match writer_tx.try_send(PersistOp::UpsertBatch(rows)) {
            Ok(()) => {}
            Err(TrySendError::Full(PersistOp::UpsertBatch(overflow))) => {
                self.async_refresh
                    .dirty_browser_tab_ids
                    .extend(overflow.into_iter().map(|r| r.id));
                self.schedule_tab_persist_timer(cx);
            }
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => {
                self.async_refresh.browser_tab_writer = None;
                self.push_toast(WRITER_STOPPED_TOAST, true);
            }
        }
    }

    fn schedule_debounced_tab_persist(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.insert(id);
        self.schedule_tab_persist_timer(cx);
    }

    fn schedule_tab_persist_timer(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn spawn_delete_browser_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.remove(&id);
        self.send_tab_op(PersistOp::Delete(id), Some(cx));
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
        if changed {
            self.send_tab_op(PersistOp::SetActive(active_pid, active_tab_id), Some(cx));
        }
    }

    /// Flushes all debounced upserts and waits for the serial DB writer to drain every queued
    /// upsert, delete, and active-tab marker before app exit (`Y8`, `P2-2`).
    pub fn flush_browser_tab_persistence(&mut self) {
        let pending: Vec<PersistOp> = self
            .async_refresh
            .pending_browser_tab_ops
            .drain(..)
            .collect();
        let rows = self.drain_dirty_rows();
        if let Some(writer) = &self.async_refresh.browser_tab_writer {
            for op in pending {
                let _ = writer.tx.send(op);
            }
            if !rows.is_empty() {
                let _ = writer.tx.send(PersistOp::UpsertBatch(rows));
            }
            let _ = writer.flush_sync();
        } else {
            for op in pending {
                apply_persist_op_sync(&self.runtime, op);
            }
            if !rows.is_empty() {
                apply_persist_op_sync(&self.runtime, PersistOp::UpsertBatch(rows));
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

    pub fn browser_tab_meta(&self, id: u64) -> Option<&BrowserTabMeta> {
        self.browser_tabs.iter().find(|t| t.id == id)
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
                    .is_none_or(|p| valid.iter().any(|v| v == p))
            });
            if self.browser_tabs.len() != before {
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
        self.browser_tabs.push(BrowserTabMeta {
            id,
            project_id,
            url: url.clone(),
            lifecycle_state: BrowserTabState::Unloaded,
            ..Default::default()
        });
        if let Some(u) = url {
            if self.pending_browser_navs.len() >= MAX_BROWSER_TABS_PER_PROJECT {
                self.pending_browser_navs.remove(0);
            }
            self.pending_browser_navs.push((id, u));
        }
        if let Some(row) = self.persisted_row_for(id) {
            self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
        }
        if active {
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
        let key = normalize_url_key(&url);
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
        self.open_new_browser_tab(Some(url), cx)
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
            meta.url = Some(u);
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
        if durable {
            self.schedule_debounced_tab_persist(id, cx);
        }
        if changed || durable {
            cx.notify();
        }
    }
}
