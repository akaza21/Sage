use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use super::{
    WorkspaceNotifyError,
    cancel::{ThreadCounter, WatchCancel},
    reject,
    unix_events::{self, SkipFolder},
    watch::WatchedFolder,
};

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
mod macos_editor;

pub(super) fn spawn_folder_watch(
    folder: WatchedFolder,
    path: PathBuf,
    cancel: Arc<WatchCancel>,
    threads: Arc<ThreadCounter>,
    incomplete: Option<Arc<AtomicBool>>,
    mut deliver: impl FnMut(String, u32) + Send + 'static,
    failed: impl FnOnce() + Send + 'static,
) -> Result<(), WorkspaceNotifyError> {
    let skip = match folder {
        WatchedFolder::Checkout => unix_events::skip_checkout_folder,
        WatchedFolder::Git => unix_events::skip_git_folder,
    };
    let prepared = prepare_root(&path, skip).map_err(|_| reject("notify-substituted"))?;
    #[cfg(target_os = "linux")]
    if let Some(flag) = &incomplete {
        flag.store(
            prepared.is_incomplete(),
            std::sync::atomic::Ordering::Release,
        );
    }
    #[cfg(target_os = "macos")]
    let _ = incomplete;
    #[cfg(target_os = "macos")]
    let (armed_tx, armed_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let guard = threads.enter();
    let thread_cancel = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("sage-workspace-notify".into())
        .spawn(move || {
            let _guard = guard;
            #[cfg(target_os = "macos")]
            let result = macos::run_with_armed(
                prepared,
                &thread_cancel,
                || {
                    let _ = armed_tx.send(());
                },
                &mut deliver,
            );
            #[cfg(target_os = "linux")]
            let result = linux::run_with_status(prepared, &thread_cancel, incomplete, &mut deliver);
            if result.is_err() && !thread_cancel.is_cancelled() {
                failed();
            }
        })
        .map_err(|_| reject("notify-substituted"))?;
    #[cfg(target_os = "macos")]
    if armed_rx.recv().is_err() && !cancel.is_cancelled() {
        return Err(reject("notify-substituted"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn prepare_root(root: &Path, _skip: SkipFolder) -> std::io::Result<macos::Prepared> {
    macos::prepare(root)
}

#[cfg(target_os = "linux")]
pub(crate) fn prepare_root(root: &Path, skip: SkipFolder) -> std::io::Result<linux::Prepared> {
    linux::prepare(root, Some(skip))
}

#[cfg(target_os = "macos")]
pub fn run_prepared(
    prepared: macos::Prepared,
    cancel: &WatchCancel,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    macos::run(prepared, cancel, deliver)
}

#[cfg(target_os = "linux")]
pub fn run_prepared(
    prepared: linux::Prepared,
    cancel: &WatchCancel,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    linux::run(prepared, cancel, deliver)
}

#[cfg(target_os = "macos")]
pub fn prepare_editor_watch(path: &Path) -> std::io::Result<macos::Prepared> {
    macos::prepare_editor(path)
}

#[cfg(target_os = "linux")]
pub fn prepare_editor_watch(path: &Path) -> std::io::Result<linux::Prepared> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "editor watch parent")
    })?;
    linux::prepare(parent, None)
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::mpsc, time::Duration};

    use sage_test_support::temp_dir::TestTempDir;

    use super::*;

    #[test]
    fn unix_workspace_root_watch_reports_change_or_overflow_then_cancels() {
        let directory = TestTempDir::new("sage-workspace-notify");
        let cancel = Arc::new(WatchCancel::new());
        let (notices, received) = mpsc::sync_channel(64);
        let worker = std::thread::spawn({
            let directory = directory.to_path_buf();
            let cancel = Arc::clone(&cancel);
            move || {
                let prepared = prepare_root(&directory, unix_events::skip_checkout_folder)?;
                run_prepared(prepared, &cancel, &mut |relative, action| {
                    let _ = notices.send((relative, action));
                })
            }
        });

        let saw_notice = (0..20).any(|index| {
            fs::write(directory.join(format!("notes-{index}.md")), "created").unwrap();
            received.recv_timeout(Duration::from_millis(150)).is_ok()
        });
        assert!(saw_notice, "a created file reports a change or a resync");

        cancel.cancel();
        worker.join().unwrap().expect("a cancelled watch succeeds");
    }
}
