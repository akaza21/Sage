//! Single ordered bounded background SQLite writer for `browser_tabs` (`Y8`/`BB6`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use sage_workbench_store::PersistedBrowserTab;

use crate::runtime::BackendRuntime;

const TAB_WRITER_QUEUE_CAP: usize = 64;
const TAB_WRITER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum PersistOp {
    UpsertBatch(Vec<PersistedBrowserTab>),
    Delete(u64),
    SetActive(Option<String>, Option<u64>),
    PruneMissing(Vec<String>),
    Flush(mpsc::SyncSender<bool>),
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
