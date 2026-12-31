//! Parallel directory and file prefetch pool with cooperative cancellation
//! wakeups and per-worker `ScanScratch` reuse (`#1407`).

use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::Scope,
    time::Instant,
};

use crate::ignore_rules::FolderChain;

use super::{
    classify::{WalkContext, classify_directory},
    contained_dir::open_contained_dir,
    control::CancelHookGuard,
    file_scan::{FileScan, ScanScratch},
    flat_scan::{FlatScan, SlotPanicGuard},
};

const FOLDERS_AHEAD_PER_WORKER: u64 = 5;

pub(super) struct QueuedFolder {
    pub(super) path: PathBuf,
    pub(super) relative: String,
    pub(super) depth: usize,
    pub(super) parent_rules: FolderChain,
}

pub(super) struct Listing {
    pub(super) entries_visited: u64,
    pub(super) had_error: bool,
    pub(super) hit_entries_cap: bool,
    pub(super) subdirs: Vec<(PathBuf, String)>,
    pub(super) folder_rules: FolderChain,
    pub(super) scans: Option<Arc<FlatScan>>,
}

struct Job {
    id: u64,
    directory: PathBuf,
    relative: String,
    parent_rules: FolderChain,
    deadline: Option<Instant>,
    bytes_left: u64,
}

#[derive(Default)]
struct PoolQueues {
    folder_jobs: VecDeque<Job>,
    active_scans: VecDeque<Weak<FlatScan>>,
    closed: bool,
}

enum WorkItem {
    Folder(Job),
    File(Arc<FlatScan>, usize),
}

pub(super) struct Prefetch {
    pool: Arc<(Mutex<PoolQueues>, Condvar)>,
    results: mpsc::Receiver<(u64, Option<Listing>)>,
    ready: HashMap<u64, Option<Listing>>,
    submitted: u64,
    ahead: u64,
    stop: Arc<AtomicBool>,
    _cancel_guard: CancelHookGuard,
}

pub(super) fn search_threads() -> usize {
    std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(8)
}

impl Prefetch {
    pub(super) fn start<'scope>(
        scope: &'scope Scope<'scope, '_>,
        context: WalkContext<'scope>,
    ) -> Option<Self> {
        let workers = context.engine.threads.saturating_sub(1);
        if workers == 0 || context.engine.control.is_cancelled() {
            return None;
        }
        let ahead = workers as u64 * FOLDERS_AHEAD_PER_WORKER;
        let queue_bound = usize::try_from(ahead).unwrap_or(usize::MAX);
        let pool = Arc::new((Mutex::new(PoolQueues::default()), Condvar::new()));
        let (sender, results) = mpsc::sync_channel(queue_bound);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel_guard = {
            let pool = Arc::clone(&pool);
            let stop = Arc::clone(&stop);
            context.engine.control.on_cancel(move || {
                stop_pool(&pool, &stop);
            })
        };
        for _ in 0..workers {
            let sender = sender.clone();
            let pool = Arc::clone(&pool);
            let stop = Arc::clone(&stop);
            scope.spawn(move || {
                let mut scratch = ScanScratch::new();
                while let Some(item) = next_work_item(&pool, &context, &stop) {
                    match item {
                        WorkItem::Folder(job) => {
                            let id = job.id;
                            let mut delivered = false;
                            let _ = catch_unwind(AssertUnwindSafe(|| {
                                if let Some(listing) = read_folder(context, job, &pool, &stop) {
                                    delivered = true;
                                    let _ = sender.send((id, Some(listing)));
                                }
                            }));
                            if !delivered && sender.send((id, None)).is_err() {
                                break;
                            }
                        }
                        WorkItem::File(flat, idx) => {
                            let mut guard = SlotPanicGuard(&flat, false);
                            let scan = if stop.load(Ordering::Acquire)
                                || context.engine.control.is_cancelled()
                            {
                                FileScan::Cancelled
                            } else {
                                let (name, rel) = &flat.files[idx];
                                context.engine.scan_file(
                                    context.workspace,
                                    flat.dir.as_ref(),
                                    rel,
                                    name,
                                    context.query,
                                    flat.bytes_left,
                                    &mut scratch,
                                )
                            };
                            flat.finish(idx, scan);
                            guard.1 = true;
                        }
                    }
                }
            });
        }
        Some(Self {
            pool,
            results,
            ready: HashMap::new(),
            submitted: 0,
            ahead,
            stop,
            _cancel_guard: cancel_guard,
        })
    }

    pub(super) fn wake_workers(&self) -> &Condvar {
        &self.pool.1
    }

    pub(super) fn submit_ahead(
        &mut self,
        queue: &VecDeque<QueuedFolder>,
        front: u64,
        deadline: Option<Instant>,
        bytes_left: u64,
    ) {
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        self.submitted = self.submitted.max(front);
        let mut queues = sage_core::sync::lock(&self.pool.0);
        if queues.closed {
            return;
        }
        let mut pushed = false;
        while self.submitted < front + self.ahead {
            let Some(folder) = queue.get((self.submitted - front) as usize) else {
                break;
            };
            queues.folder_jobs.push_back(Job {
                id: self.submitted,
                directory: folder.path.clone(),
                relative: folder.relative.clone(),
                parent_rules: folder.parent_rules.clone(),
                deadline,
                bytes_left,
            });
            self.submitted += 1;
            pushed = true;
        }
        if pushed {
            self.pool.1.notify_all();
        }
    }

    pub(super) fn take(&mut self, id: u64) -> Option<Listing> {
        if id >= self.submitted || self.stop.load(Ordering::Acquire) {
            return None;
        }
        loop {
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            if let Some(listing) = self.ready.remove(&id) {
                return listing;
            }
            let (done, listing) = self.results.recv().ok()?;
            self.ready.insert(done, listing);
        }
    }
}

impl Drop for Prefetch {
    fn drop(&mut self) {
        stop_pool(&self.pool, &self.stop);
    }
}

fn stop_pool(pool: &(Mutex<PoolQueues>, Condvar), stop: &AtomicBool) {
    stop.store(true, Ordering::Release);
    let mut queues = sage_core::sync::lock(&pool.0);
    queues.closed = true;
    queues.folder_jobs.clear();
    for weak in queues.active_scans.drain(..) {
        if let Some(flat) = weak.upgrade() {
            flat.stop();
        }
    }
    pool.1.notify_all();
}

fn next_work_item(
    pool: &(Mutex<PoolQueues>, Condvar),
    context: &WalkContext<'_>,
    stop: &AtomicBool,
) -> Option<WorkItem> {
    let mut queues = sage_core::sync::lock(&pool.0);
    loop {
        if queues.closed || stop.load(Ordering::Acquire) || context.engine.control.is_cancelled() {
            return None;
        }
        let mut keep = queues.active_scans.len();
        while keep > 0 {
            keep -= 1;
            let Some(weak) = queues.active_scans.pop_front() else {
                break;
            };
            if let Some(flat) = weak.upgrade() {
                if let Some(idx) = flat.claim(context.engine, stop) {
                    queues.active_scans.push_front(weak);
                    return Some(WorkItem::File(flat, idx));
                }
                if !sage_core::sync::lock(&flat.inner).stopped {
                    queues.active_scans.push_back(weak);
                }
            }
        }
        if let Some(job) = queues.folder_jobs.pop_front() {
            return Some(WorkItem::Folder(job));
        }
        queues = pool
            .1
            .wait(queues)
            .unwrap_or_else(|poison| poison.into_inner());
    }
}

fn read_folder(
    context: WalkContext<'_>,
    job: Job,
    pool: &(Mutex<PoolQueues>, Condvar),
    stop: &AtomicBool,
) -> Option<Listing> {
    let stopped = || {
        stop.load(Ordering::Acquire)
            || context.engine.control.is_cancelled()
            || job
                .deadline
                .is_some_and(|deadline| context.engine.now() >= deadline)
    };
    let classified = classify_directory(
        context,
        &job.directory,
        &job.relative,
        &job.parent_rules,
        context.engine.limits.max_entries,
        stopped,
    )?;
    if stopped() {
        return None;
    }
    let scans = if classified.files.is_empty() {
        None
    } else {
        let dir = open_contained_dir(context.workspace, &job.relative).ok();
        let flat = Arc::new(FlatScan::new(
            dir,
            classified.files,
            job.bytes_left,
            job.deadline,
        ));
        let mut queues = sage_core::sync::lock(&pool.0);
        if !queues.closed && !context.engine.control.is_cancelled() {
            queues.active_scans.push_back(Arc::downgrade(&flat));
            pool.1.notify_all();
        } else {
            flat.stop();
        }
        Some(flat)
    };
    Some(Listing {
        entries_visited: classified.entries_visited,
        had_error: classified.had_error,
        hit_entries_cap: classified.hit_entries_cap,
        subdirs: classified.subdirs,
        folder_rules: classified.folder_rules,
        scans,
    })
}
