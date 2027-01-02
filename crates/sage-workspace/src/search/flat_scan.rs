use std::{
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use crate::Workspace;

use super::{
    contained_dir::ContainedDir,
    engine::SearchEngine,
    file_scan::{FileScan, ScanQuery, ScanScratch},
};

const SCAN_WINDOW: usize = 64;

pub(super) struct FlatScanInner {
    next_idx: usize,
    consumed: usize,
    window_limit: usize,
    bytes_scanned: u64,
    matches_found: usize,
    slots: Vec<Option<FileScan>>,
    pub(super) stopped: bool,
}

pub(super) struct FlatScan {
    pub(super) dir: Option<ContainedDir>,
    pub(super) files: Vec<(String, String)>,
    pub(super) bytes_left: u64,
    deadline: Option<Instant>,
    pub(super) inner: Mutex<FlatScanInner>,
    ready: Condvar,
}

impl FlatScan {
    pub(super) fn new(
        dir: Option<ContainedDir>,
        files: Vec<(String, String)>,
        bytes_left: u64,
        deadline: Option<Instant>,
    ) -> Self {
        let cap = SCAN_WINDOW.min(files.len()).max(1);
        let mut slots = Vec::with_capacity(cap);
        slots.resize_with(cap, || None);
        Self {
            dir,
            files,
            bytes_left,
            deadline,
            inner: Mutex::new(FlatScanInner {
                next_idx: 0,
                consumed: 0,
                window_limit: cap,
                bytes_scanned: 0,
                matches_found: 0,
                slots,
                stopped: false,
            }),
            ready: Condvar::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.files.len()
    }

    pub(super) fn stop(&self) {
        let mut inner = sage_core::sync::lock(&self.inner);
        inner.stopped = true;
        self.ready.notify_all();
    }

    pub(super) fn claim(&self, engine: &SearchEngine, stop: &AtomicBool) -> Option<usize> {
        if stop.load(Ordering::Acquire)
            || engine.control.is_cancelled()
            || self.deadline.is_some_and(|d| engine.now() >= d)
        {
            return None;
        }
        let mut inner = sage_core::sync::lock(&self.inner);
        if inner.stopped
            || inner.next_idx >= inner.window_limit
            || inner.matches_found >= engine.limits.max_results
            || inner.bytes_scanned > self.bytes_left
        {
            return None;
        }
        let idx = inner.next_idx;
        inner.next_idx += 1;
        Some(idx)
    }

    pub(super) fn finish(&self, idx: usize, scan: FileScan) {
        let mut inner = sage_core::sync::lock(&self.inner);
        if !inner.stopped {
            if let FileScan::Opened(body) = &scan {
                inner.bytes_scanned = inner.bytes_scanned.saturating_add(body.charged_bytes());
                inner.matches_found += body.match_count();
            }
            let cap = inner.slots.len();
            inner.slots[idx % cap] = Some(scan);
        }
        self.ready.notify_all();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "take falls back to scan_file with caller scratch buffer when a slot is unclaimed"
    )]
    pub(super) fn take(
        &self,
        idx: usize,
        workspace: &Workspace,
        engine: &SearchEngine,
        query: ScanQuery<'_>,
        bytes_left: u64,
        pool_notify: &Condvar,
        scratch: &mut ScanScratch,
    ) -> FileScan {
        let mut inner = sage_core::sync::lock(&self.inner);
        let cap = inner.slots.len();
        loop {
            if engine.control.is_cancelled() {
                return FileScan::Cancelled;
            }
            if let Some(scan) = inner.slots[idx % cap].take() {
                inner.consumed = idx + 1;
                let new_limit = (inner.consumed + cap).min(self.files.len());
                let wake = new_limit > inner.window_limit;
                inner.window_limit = new_limit;
                drop(inner);
                if wake {
                    pool_notify.notify_all();
                }
                return scan;
            }
            if inner.next_idx <= idx || inner.stopped {
                if inner.next_idx <= idx {
                    inner.next_idx = idx + 1;
                    inner.consumed = idx + 1;
                    let new_limit = (inner.consumed + cap).min(self.files.len());
                    let wake = new_limit > inner.window_limit;
                    inner.window_limit = new_limit;
                    drop(inner);
                    if wake {
                        pool_notify.notify_all();
                    }
                } else {
                    drop(inner);
                }
                if engine.control.is_cancelled() {
                    return FileScan::Cancelled;
                }
                let (name, rel) = &self.files[idx];
                return engine.scan_file(
                    workspace,
                    self.dir.as_ref(),
                    rel,
                    name,
                    query,
                    bytes_left,
                    scratch,
                );
            }
            inner = self
                .ready
                .wait(inner)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }
}

pub(super) struct SlotPanicGuard<'a>(pub(super) &'a FlatScan, pub(super) bool);

impl Drop for SlotPanicGuard<'_> {
    fn drop(&mut self) {
        if !self.1 {
            self.0.stop();
        }
    }
}
