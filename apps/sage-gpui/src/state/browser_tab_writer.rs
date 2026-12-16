//! Single ordered bounded background SQLite writer for `browser_tabs` (`Y8`/`BB6`).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use sage_workbench_store::PersistedBrowserTab;

use super::BrowserTabMeta;
use crate::browser::{
    MAX_URL_BYTES, lifecycle::BrowserTabState, sanitize_url_for_persistence as clean_url,
};
use crate::runtime::BackendRuntime;

const TAB_WRITER_QUEUE_CAP: usize = 64;
const MAX_PENDING_TAB_OPS: usize = 64;
const TAB_WRITER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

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
    SetActive(Option<String>, Option<u64>),
    PruneMissing(Vec<String>),
    Flush(mpsc::SyncSender<bool>),
}

/// Coalesces overflow `PersistOp` entries into bounded pending queues when the writer channel
/// is temporarily full so deletes, active-tab markers, prunes, and new tabs are never dropped (`P2-2`).
pub(super) fn coalesce_overflow_tab_op(
    op: PersistOp,
    dirty_ids: &mut HashSet<u64>,
    pending_ops: &mut VecDeque<PersistOp>,
) {
    match op {
        PersistOp::UpsertBatch(rows) => dirty_ids.extend(rows.into_iter().map(|r| r.id)),
        PersistOp::Delete(id) => {
            dirty_ids.remove(&id);
            if !pending_ops
                .iter()
                .any(|p| matches!(p, PersistOp::Delete(d) if *d == id))
            {
                if pending_ops.len() >= MAX_PENDING_TAB_OPS {
                    pending_ops.pop_front();
                }
                pending_ops.push_back(PersistOp::Delete(id));
            }
        }
        PersistOp::SetActive(pid, tid) => {
            pending_ops.retain(|p| !matches!(p, PersistOp::SetActive(p0, _) if p0 == &pid));
            if pending_ops.len() >= MAX_PENDING_TAB_OPS {
                pending_ops.pop_front();
            }
            pending_ops.push_back(PersistOp::SetActive(pid, tid));
        }
        PersistOp::PruneMissing(valid) => {
            pending_ops.retain(|p| !matches!(p, PersistOp::PruneMissing(_)));
            if pending_ops.len() >= MAX_PENDING_TAB_OPS {
                pending_ops.pop_front();
            }
            pending_ops.push_back(PersistOp::PruneMissing(valid));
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
