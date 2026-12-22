//! Single ordered bounded background SQLite writer for `browser_tabs` (`Y8`/`BB6`).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::time::{Duration, Instant};

use gpui::Context;
use sage_workbench_store::PersistedBrowserTab;

use super::{BrowserTabMeta, WorkbenchState};
use crate::browser::{
    MAX_URL_BYTES, lifecycle::BrowserTabState, sanitize_url_for_persistence as clean_url,
};
use crate::runtime::BackendRuntime;

const TAB_WRITER_QUEUE_CAP: usize = 64;
const MAX_PENDING_TAB_OPS: usize = 64;
const MAX_COALESCED_DELETES: usize = 512;
const TAB_WRITER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
const TAB_PERSIST_DEBOUNCE: Duration = Duration::from_secs(1);
const TAB_PERSIST_MAX_WAIT: Duration = Duration::from_secs(5);
const CAP_TOAST: &str = "Browser tab storage limit (512) reached; close old tabs to save new ones.";
const WRITER_STOPPED_TOAST: &str = "Browser tab persistence writer stopped unexpectedly.";

pub(super) fn build_persisted_row(tabs: &[BrowserTabMeta], id: u64) -> Option<PersistedBrowserTab> {
    let target = tabs.iter().find(|t| t.id == id)?;
    let position = tabs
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
        pinned_app_id: target.pinned_app_id.clone(),
    })
}

pub(super) fn hydrate_persisted_browser_tabs(
    rows: Vec<PersistedBrowserTab>,
) -> (Vec<BrowserTabMeta>, u64) {
    let mut max_id = 0u64;
    let tabs = rows
        .into_iter()
        .map(|row| {
            max_id = max_id.max(row.id);
            BrowserTabMeta {
                id: row.id,
                project_id: row.project_id,
                url: row.url,
                title: row.title,
                pinned_app_id: row.pinned_app_id,
                lifecycle_state: BrowserTabState::Unloaded,
                is_active: row.is_active,
                ..Default::default()
            }
        })
        .collect();
    (tabs, max_id.saturating_add(1).max(1))
}

pub(super) enum PersistOp {
    UpsertBatch(Vec<PersistedBrowserTab>),
    Delete(u64),
    DeleteBatch(Vec<u64>),
    SetActive(Option<String>, Option<u64>),
    PruneMissing(Vec<String>),
    Flush(mpsc::SyncSender<bool>),
}

fn evict_one_non_delete_if_full(pending_ops: &mut VecDeque<PersistOp>) -> bool {
    if pending_ops.len() < MAX_PENDING_TAB_OPS {
        return true;
    }
    if let Some(pos) = pending_ops
        .iter()
        .position(|op| !matches!(op, PersistOp::Delete(_) | PersistOp::DeleteBatch(_)))
    {
        pending_ops.remove(pos);
        true
    } else {
        false
    }
}

fn push_coalesced_delete(pending_ops: &mut VecDeque<PersistOp>, id: u64) {
    let already = pending_ops.iter().any(|p| match p {
        PersistOp::Delete(d) => *d == id,
        PersistOp::DeleteBatch(ids) => ids.contains(&id),
        _ => false,
    });
    if already {
        return;
    }
    if let Some(PersistOp::DeleteBatch(ids)) = pending_ops
        .iter_mut()
        .rev()
        .find(|p| matches!(p, PersistOp::DeleteBatch(_)))
        && ids.len() < MAX_COALESCED_DELETES
    {
        ids.push(id);
        return;
    }
    if !evict_one_non_delete_if_full(pending_ops)
        && let Some(PersistOp::Delete(first)) = pending_ops.pop_front()
    {
        pending_ops.push_back(PersistOp::DeleteBatch(vec![first, id]));
        return;
    }
    pending_ops.push_back(PersistOp::DeleteBatch(vec![id]));
}

/// Coalesces overflow `PersistOp` entries into bounded pending queues when the writer channel
/// is temporarily full so deletes, active-tab markers, prunes, and new tabs are never dropped (`P2-2`, `P3-14`, `P3-17`).
pub(super) fn coalesce_overflow_tab_op(
    op: PersistOp,
    dirty_ids: &mut HashSet<u64>,
    pending_ops: &mut VecDeque<PersistOp>,
) {
    match op {
        PersistOp::UpsertBatch(rows) => dirty_ids.extend(rows.into_iter().map(|r| r.id)),
        PersistOp::Delete(id) => {
            dirty_ids.remove(&id);
            push_coalesced_delete(pending_ops, id);
        }
        PersistOp::DeleteBatch(ids) => {
            for id in ids {
                dirty_ids.remove(&id);
                push_coalesced_delete(pending_ops, id);
            }
        }
        PersistOp::SetActive(pid, tid) => {
            pending_ops.retain(|p| !matches!(p, PersistOp::SetActive(p0, _) if p0 == &pid));
            if evict_one_non_delete_if_full(pending_ops) {
                pending_ops.push_back(PersistOp::SetActive(pid, tid));
            }
        }
        PersistOp::PruneMissing(valid) => {
            pending_ops.retain(|p| !matches!(p, PersistOp::PruneMissing(_)));
            if evict_one_non_delete_if_full(pending_ops) {
                pending_ops.push_back(PersistOp::PruneMissing(valid));
            }
        }
        PersistOp::Flush(_) => {}
    }
}

pub(super) fn apply_persist_op_sync(rt: &BackendRuntime, op: PersistOp) {
    match op {
        PersistOp::UpsertBatch(rows) => {
            for r in rows {
                let _ = rt.settings().upsert_browser_tab(&r);
            }
        }
        PersistOp::Delete(id) => {
            let _ = rt.settings().delete_browser_tab(id);
        }
        PersistOp::DeleteBatch(ids) => {
            for id in ids {
                let _ = rt.settings().delete_browser_tab(id);
            }
        }
        PersistOp::SetActive(pid, tid) => {
            let _ = rt.settings().set_active_browser_tab(pid.as_deref(), tid);
        }
        PersistOp::PruneMissing(v) => {
            let _ = rt.settings().prune_browser_tabs_for_missing_projects(&v);
        }
        PersistOp::Flush(_) => {}
    }
}

pub(super) struct BrowserTabWriter {
    pub(super) tx: mpsc::SyncSender<PersistOp>,
    pub(super) cap_hit: Arc<AtomicBool>,
}

impl BrowserTabWriter {
    pub(super) fn start(rt: BackendRuntime) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel::<PersistOp>(TAB_WRITER_QUEUE_CAP);
        let cap_hit = Arc::new(AtomicBool::new(false));
        let cap_hit_bg = Arc::clone(&cap_hit);
        std::thread::Builder::new()
            .name("sage-browser-tabs-db".to_owned())
            .spawn(move || {
                while let Ok(op) = rx.recv() {
                    match op {
                        PersistOp::UpsertBatch(rows) => {
                            for r in rows {
                                if matches!(rt.settings().upsert_browser_tab(&r), Ok(false)) {
                                    cap_hit_bg.store(true, Ordering::Release);
                                }
                            }
                        }
                        PersistOp::Delete(id) => {
                            let _ = rt.settings().delete_browser_tab(id);
                        }
                        PersistOp::DeleteBatch(ids) => {
                            for id in ids {
                                let _ = rt.settings().delete_browser_tab(id);
                            }
                        }
                        PersistOp::SetActive(pid, tid) => {
                            let _ = rt.settings().set_active_browser_tab(pid.as_deref(), tid);
                        }
                        PersistOp::PruneMissing(v) => {
                            let _ = rt.settings().prune_browser_tabs_for_missing_projects(&v);
                        }
                        PersistOp::Flush(ack) => {
                            let _ = ack.send(cap_hit_bg.swap(false, Ordering::AcqRel));
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to start browser tab persistence writer: {e}"))?;
        Ok(Self { tx, cap_hit })
    }

    pub(super) fn flush_sync(&self) -> bool {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx.send(PersistOp::Flush(tx)).is_ok()
            && rx.recv_timeout(TAB_WRITER_FLUSH_TIMEOUT).unwrap_or(false)
    }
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

    pub(super) fn send_tab_op(&mut self, op: PersistOp, cx: Option<&mut Context<Self>>) {
        let Some((tx, cap_hit)) = self.writer_handle() else {
            return;
        };
        if cap_hit.swap(false, Ordering::AcqRel) {
            self.push_toast(CAP_TOAST, false);
        }
        if !self.async_refresh.pending_browser_tab_ops.is_empty() {
            coalesce_overflow_tab_op(
                op,
                &mut self.async_refresh.dirty_browser_tab_ids,
                &mut self.async_refresh.pending_browser_tab_ops,
            );
            if let Some(cx) = cx {
                self.schedule_tab_persist_timer(cx);
            }
            return;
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

    pub(super) fn persisted_row_for(&self, id: u64) -> Option<PersistedBrowserTab> {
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

    pub(super) fn schedule_debounced_tab_persist(&mut self, id: u64, cx: &mut Context<Self>) {
        self.async_refresh.dirty_browser_tab_ids.insert(id);
        self.schedule_tab_persist_timer(cx);
    }

    fn schedule_tab_persist_timer(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let first = *self
            .async_refresh
            .browser_tab_persist_first_dirty
            .get_or_insert(now);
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

    /// Flushes all debounced upserts and waits for the serial DB writer to drain every queued
    /// upsert, delete, and active-tab marker before app exit (`Y8`, `P2-2`, `P3-14`).
    pub fn flush_browser_tab_persistence(&mut self) {
        let mut set_actives = Vec::new();
        let mut earlier = Vec::new();
        for op in self.async_refresh.pending_browser_tab_ops.drain(..) {
            if matches!(op, PersistOp::SetActive(..)) {
                set_actives.push(op);
            } else {
                earlier.push(op);
            }
        }
        let rows = self.drain_dirty_rows();
        let mut ordered = earlier;
        if !rows.is_empty() {
            ordered.push(PersistOp::UpsertBatch(rows));
        }
        ordered.extend(set_actives);
        if let Some(writer) = &self.async_refresh.browser_tab_writer {
            for op in ordered {
                let _ = writer.tx.send(op);
            }
            let _ = writer.flush_sync();
        } else {
            for op in ordered {
                apply_persist_op_sync(&self.runtime, op);
            }
        }
    }
}
