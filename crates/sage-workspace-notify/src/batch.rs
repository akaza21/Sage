use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Duration,
};

use serde::Serialize;

use super::{
    MAX_ROOTS, OVERFLOW_RELATIVE_PATH, WorkspaceNotifyNotice,
    cancel::{ThreadCounter, WatchCancel},
    git_relevance::{GitRefresh, GitWindow},
};

/// How long the first notice of a batch waits for others. The WebView's Git
/// refresh settles for 300 ms anyway, so 100 ms adds no visible delay while
/// capping a build's writes at ten events a second.
pub(super) const NOTICE_BATCH_WINDOW: Duration = Duration::from_millis(100);
/// The most notices one event carries; the WebView refuses a larger event
/// (`MAX_NOTIFY_BATCH_NOTICES` in `workspaceNotifyCompose.ts`, which must stay
/// equal). A folder refresh per notice is the WebView's cost, and a root
/// with more changes than this in 100 ms is cheaper to resync once.
pub(super) const MAX_BATCH_NOTICES: usize = 256;

// A full batch spreads its paths over at most MAX_ROOTS roots, so its
// largest root holds several and resyncing it always makes room.
const _: () = assert!(MAX_ROOTS * 2 <= MAX_BATCH_NOTICES);

const RESYNC_KIND: &str = "resync";
const IGNORED_KIND: &str = "ignored";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceNotifyBatch {
    pub notices: Vec<WorkspaceNotifyNotice>,
}

/// A queued path: its root, its path, and whether it stands for changes
/// inside an ignored folder rather than for the path itself.
type PathKey = (String, String, bool);

fn path_key(notice: &WorkspaceNotifyNotice) -> PathKey {
    (
        notice.root_id.clone(),
        notice.relative_path.clone(),
        notice.kind == IGNORED_KIND,
    )
}

#[derive(Debug, Default)]
pub(super) struct NoticeBatch {
    git_windows: HashMap<String, GitWindow>,
    notices: Vec<WorkspaceNotifyNotice>,
    index: HashMap<PathKey, usize>,
    /// The resync notice of each root that overflowed or lost records. Its
    /// paths are dropped, since the resync reloads every listing they touch.
    resyncs: Vec<WorkspaceNotifyNotice>,
}

impl NoticeBatch {
    pub(super) fn push_record(
        &mut self,
        notice: WorkspaceNotifyNotice,
        original: &str,
        directory: bool,
        moved: bool,
    ) {
        self.git_windows
            .entry(notice.root_id.clone())
            .or_default()
            .push(
                original,
                directory,
                moved,
                (notice.kind == IGNORED_KIND).then_some(notice.relative_path.as_str()),
            );
        self.push(notice);
    }

    pub(super) fn take_git_windows(&mut self) -> HashMap<String, GitWindow> {
        std::mem::take(&mut self.git_windows)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.notices.is_empty() && self.resyncs.is_empty()
    }

    fn len(&self) -> usize {
        self.notices.len() + self.resyncs.len()
    }

    pub(super) fn push(&mut self, notice: WorkspaceNotifyNotice) {
        if self.resyncing(&notice.root_id) {
            return;
        }
        if notice.kind == RESYNC_KIND {
            self.resync(notice);
        } else {
            let key = path_key(&notice);
            if let Some(&slot) = self.index.get(&key) {
                let existing = self.notices[slot].kind.as_str();
                if !matches!(
                    (existing, notice.kind.as_str()),
                    ("created", "changed") | ("deleted", "changed")
                ) {
                    self.notices[slot].kind = notice.kind;
                }
                return;
            }
            self.index.insert(key, self.notices.len());
            self.notices.push(notice);
        }
        while self.len() > MAX_BATCH_NOTICES {
            let Some(fullest) = self.fullest_root() else {
                break;
            };
            let template = self
                .notices
                .iter()
                .find(|queued| queued.root_id == fullest)
                .cloned()
                .expect("the fullest root has a queued path");
            self.resync(template);
        }
    }

    pub(super) fn take(&mut self) -> WorkspaceNotifyBatch {
        self.index.clear();
        let mut notices = std::mem::take(&mut self.notices);
        notices.append(&mut self.resyncs);
        WorkspaceNotifyBatch { notices }
    }

    fn resyncing(&self, root_id: &str) -> bool {
        self.resyncs.iter().any(|resync| resync.root_id == root_id)
    }

    fn fullest_root(&self) -> Option<String> {
        let mut counts = HashMap::<&str, usize>::new();
        for queued in &self.notices {
            *counts.entry(queued.root_id.as_str()).or_default() += 1;
        }
        counts
            .into_iter()
            .max_by(|left, right| left.1.cmp(&right.1).then(right.0.cmp(left.0)))
            .map(|(root, _)| root.to_string())
    }

    fn resync(&mut self, mut notice: WorkspaceNotifyNotice) {
        notice.relative_path = OVERFLOW_RELATIVE_PATH.to_string();
        notice.kind = RESYNC_KIND.to_string();
        notice.git_relevant = None;
        self.notices
            .retain(|queued| queued.root_id != notice.root_id);
        self.index = self
            .notices
            .iter()
            .enumerate()
            .map(|(slot, queued)| (path_key(queued), slot))
            .collect();
        self.resyncs.push(notice);
    }
}

#[derive(Default)]
pub(super) struct NoticeSink {
    batch: Mutex<NoticeBatch>,
    queued: Condvar,
}

impl NoticeSink {
    pub(super) fn push_record(
        &self,
        notice: WorkspaceNotifyNotice,
        original: &str,
        directory: bool,
        moved: bool,
    ) {
        self.lock().push_record(notice, original, directory, moved);
        self.queued.notify_one();
    }

    #[cfg(test)]
    fn push(&self, notice: WorkspaceNotifyNotice) {
        self.lock().push(notice);
        self.queued.notify_one();
    }

    fn lock(&self) -> MutexGuard<'_, NoticeBatch> {
        sage_core::sync::lock(&self.batch)
    }

    /// A window opens with its first notice and lasts as long as `window` blocks.
    pub(super) fn run_emitter(
        self: &Arc<Self>,
        cancel: &WatchCancel,
        mut window: impl FnMut(),
        mut emit: impl FnMut(WorkspaceNotifyBatch, HashMap<String, GitWindow>),
    ) {
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let sink = Arc::clone(self);
            Arc::new(move || {
                let _guard = sink.lock();
                sink.queued.notify_all();
            })
        };
        cancel.register_wake(Arc::downgrade(&wake));
        loop {
            let mut batch = self.lock();
            while batch.is_empty() {
                if cancel.is_cancelled() {
                    return;
                }
                batch = self
                    .queued
                    .wait(batch)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            drop(batch);
            window();
            if cancel.is_cancelled() {
                return;
            }
            let (batch, windows) = {
                let mut pending = self.lock();
                let windows = pending.take_git_windows();
                (pending.take(), windows)
            };
            if cancel.is_cancelled() {
                return;
            }
            emit(batch, windows);
        }
    }
}

pub(super) fn spawn_notice_emitter(
    sink: Arc<NoticeSink>,
    cancel: Arc<WatchCancel>,
    threads: Arc<ThreadCounter>,
    roots: Vec<(String, std::path::PathBuf)>,
    emit: impl Fn(WorkspaceNotifyBatch) + Send + Sync + 'static,
) -> std::io::Result<()> {
    let guard = threads.enter();
    std::thread::Builder::new()
        .name("sage-workspace-notify-emit".into())
        .spawn(move || {
            let _guard = guard;
            let git = GitRefresh::new(roots);
            let emit = Arc::new(emit);
            sink.run_emitter(
                &cancel,
                || std::thread::sleep(NOTICE_BATCH_WINDOW),
                |batch, windows| git.emit(batch, windows, &cancel, emit.clone()),
            )
        })
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn notice(root: &str, path: &str, kind: &str) -> WorkspaceNotifyNotice {
        WorkspaceNotifyNotice {
            project_id: "project-a".into(),
            project_generation: 3,
            transition_epoch: 7,
            root_id: root.into(),
            relative_path: path.into(),
            kind: kind.into(),
            git_relevant: None,
        }
    }

    fn resync(root: &str) -> WorkspaceNotifyNotice {
        notice(root, OVERFLOW_RELATIVE_PATH, RESYNC_KIND)
    }

    fn batch_of(notices: &[WorkspaceNotifyNotice]) -> NoticeBatch {
        let mut batch = NoticeBatch::default();
        for notice in notices {
            batch.push(notice.clone());
        }
        batch
    }

    #[test]
    fn repeated_paths_coalesce_to_their_latest_kind_or_to_their_roots_resync() {
        let mut batch = batch_of(&[
            notice("root-a", "src/main.rs", "created"),
            notice("root-a", "src/lib.rs", "changed"),
            notice("root-a", "src/main.rs", "changed"),
            notice("root-b", "src/main.rs", "deleted"),
            notice("root-b", "src/main.rs", "changed"),
            notice("root-b", "src/recreated.rs", "deleted"),
            notice("root-b", "src/recreated.rs", "created"),
            notice("root-b", "src/removed.rs", "changed"),
            notice("root-b", "src/removed.rs", "deleted"),
            notice("root-a", "target", "created"),
            notice("root-a", "target", IGNORED_KIND),
            notice("root-a", "target", IGNORED_KIND),
        ]);
        assert_eq!(
            batch.take().notices,
            [
                notice("root-a", "src/main.rs", "created"),
                notice("root-a", "src/lib.rs", "changed"),
                notice("root-b", "src/main.rs", "deleted"),
                notice("root-b", "src/recreated.rs", "created"),
                notice("root-b", "src/removed.rs", "deleted"),
                notice("root-a", "target", "created"),
                notice("root-a", "target", IGNORED_KIND),
            ]
        );
        assert!(batch.is_empty());

        let mut lost_queue = batch_of(&[
            notice("root-a", "src/main.rs", "changed"),
            resync("root-a"),
            notice("root-a", "src/lib.rs", "changed"),
            resync("root-a"),
        ]);
        assert_eq!(lost_queue.take().notices, [resync("root-a")]);
    }

    #[test]
    fn a_burst_past_the_bound_becomes_one_resync_for_each_full_root() {
        let mut batch = batch_of(&[notice("root-c", "c", "changed"), resync("root-d")]);
        for index in 0..MAX_BATCH_NOTICES * 2 {
            batch.push(notice("root-a", &format!("a-{index}"), "changed"));
            batch.push(notice("root-b", &format!("b-{index}"), "changed"));
            assert!(batch.len() <= MAX_BATCH_NOTICES);
        }
        assert_eq!(
            batch.take().notices,
            [
                notice("root-c", "c", "changed"),
                resync("root-d"),
                resync("root-a"),
                resync("root-b"),
            ]
        );
    }

    #[test]
    fn a_burst_within_one_window_reaches_the_webview_as_one_event() {
        let sink = Arc::new(NoticeSink::default());
        let cancel = Arc::new(WatchCancel::new());
        let (window_open, window_opened) = mpsc::sync_channel(4);
        let (close_window, window_closes) = mpsc::sync_channel::<()>(4);
        let (sent, received) = mpsc::sync_channel(4);
        let emitter = std::thread::spawn({
            let sink = Arc::clone(&sink);
            let cancel = Arc::clone(&cancel);
            move || {
                sink.run_emitter(
                    &cancel,
                    || {
                        window_open.send(()).unwrap();
                        let _ = window_closes.recv();
                    },
                    |batch, _| sent.send(batch).unwrap(),
                )
            }
        });

        sink.push(notice("root-a", "src/file-0.rs", "changed"));
        window_opened.recv().unwrap();
        for index in 0..1_000 {
            let path = format!("src/file-{}.rs", index % 50);
            sink.push(notice("root-a", &path, "changed"));
        }
        close_window.send(()).unwrap();
        assert_eq!(received.recv().unwrap().notices.len(), 50);

        let late = notice("root-a", "src/late.rs", "changed");
        sink.push(late.clone());
        window_opened.recv().unwrap();
        close_window.send(()).unwrap();
        assert_eq!(received.recv().unwrap().notices, [late]);

        cancel.cancel();
        emitter.join().expect("the emitter stops once cancelled");
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn cancelling_emitter_under_concurrent_startup_never_loses_wakeup() {
        for iter in 0..500 {
            let sink = Arc::new(NoticeSink::default());
            let cancel = Arc::new(WatchCancel::new());
            let (done_tx, done_rx) = mpsc::sync_channel(1);
            let emitter = std::thread::spawn({
                let sink = Arc::clone(&sink);
                let cancel = Arc::clone(&cancel);
                move || {
                    sink.run_emitter(&cancel, || {}, |_, _| {});
                    let _ = done_tx.send(());
                }
            });
            if iter % 2 == 0 {
                std::thread::yield_now();
            }
            cancel.cancel();
            done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("emitter lost wakeup on cancel");
            emitter.join().expect("emitter stops cleanly on cancel");
        }
    }
}
