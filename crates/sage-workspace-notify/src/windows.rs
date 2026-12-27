use std::{
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, mpsc},
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};

use super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, WorkspaceNotifyError,
    cancel::{ThreadCounter, WatchCancel},
    overlapped::{
        open_notify_directory, overflow_watch_completion, parse_notify_records,
        watch_directory_changes_ref,
    },
    reject,
    watch::WatchedFolder,
};

const NOTIFY_BUFFER_BYTES: usize = 512 * 1024;
const REMOTE_NOTIFY_BUFFER_BYTES: usize = 64 * 1024;
const ERROR_INVALID_PARAMETER: i32 = 87;

fn is_unc_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

pub(super) fn spawn_folder_watch(
    _folder: WatchedFolder,
    path: PathBuf,
    cancel: Arc<WatchCancel>,
    threads: Arc<ThreadCounter>,
    _incomplete: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    deliver: impl FnMut(String, u32) + Send + 'static,
    failed: impl FnOnce() + Send + 'static,
) -> Result<(), WorkspaceNotifyError> {
    let directory_handle =
        open_notify_directory(&path).map_err(|_| reject("notify-substituted"))?;
    let initial_bytes = if is_unc_path(&path) {
        REMOTE_NOTIFY_BUFFER_BYTES
    } else {
        NOTIFY_BUFFER_BYTES
    };
    let (armed_tx, armed_rx) = mpsc::sync_channel::<()>(1);
    let guard = threads.enter();
    let thread_cancel = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("sage-workspace-notify".into())
        .spawn(move || {
            let _guard = guard;
            let result = watch_opened_directory_with_fallback(
                &thread_cancel,
                &directory_handle,
                initial_bytes,
                armed_tx,
                deliver,
            );
            if result.is_err() && !thread_cancel.is_cancelled() {
                failed();
            }
        })
        .map_err(|_| reject("notify-substituted"))?;
    if armed_rx.recv().is_err() && !cancel.is_cancelled() {
        return Err(reject("notify-substituted"));
    }
    Ok(())
}

fn watch_opened_directory_with_fallback(
    cancel: &WatchCancel,
    directory_handle: &std::fs::File,
    initial_bytes: usize,
    armed_tx: mpsc::SyncSender<()>,
    mut deliver: impl FnMut(String, u32),
) -> std::io::Result<()> {
    let mut armed = Some(armed_tx);
    match watch_with_buffer(
        cancel,
        directory_handle,
        initial_bytes,
        &mut armed,
        &mut deliver,
    ) {
        Err(err)
            if initial_bytes > REMOTE_NOTIFY_BUFFER_BYTES
                && err.raw_os_error() == Some(ERROR_INVALID_PARAMETER)
                && !cancel.is_cancelled() =>
        {
            watch_with_buffer(
                cancel,
                directory_handle,
                REMOTE_NOTIFY_BUFFER_BYTES,
                &mut armed,
                &mut deliver,
            )
        }
        other => other,
    }
}

#[cfg(test)]
fn watch_opened_directory(
    cancel: &WatchCancel,
    directory_handle: std::fs::File,
    mut deliver: impl FnMut(String, u32),
) -> std::io::Result<()> {
    let mut armed = None;
    watch_with_buffer(
        cancel,
        &directory_handle,
        NOTIFY_BUFFER_BYTES,
        &mut armed,
        &mut deliver,
    )
}

fn watch_with_buffer(
    cancel: &WatchCancel,
    directory_handle: &std::fs::File,
    buffer_bytes: usize,
    armed: &mut Option<mpsc::SyncSender<()>>,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    let mut aligned = vec![0_u64; buffer_bytes / std::mem::size_of::<u64>()];
    // SAFETY: `aligned` is a heap-allocated `u64` slice of `buffer_bytes` bytes
    // with 8-byte alignment, which exceeds `ReadDirectoryChangesW`'s 4-byte requirement.
    let buffer =
        unsafe { std::slice::from_raw_parts_mut(aligned.as_mut_ptr().cast::<u8>(), buffer_bytes) };
    let notify_filter =
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    watch_directory_changes_ref(
        directory_handle,
        buffer,
        true,
        notify_filter,
        cancel,
        || {
            if let Some(tx) = armed.take() {
                let _ = tx.send(());
            }
        },
        |completion, buf| {
            if completion.cancelled {
                return Ok(false);
            }
            if overflow_watch_completion(
                completion.completed,
                completion.received,
                completion.last_error,
            ) {
                deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                return Ok(true);
            }
            if completion.completed == 0 {
                return Err(completion.last_error.map_or_else(
                    std::io::Error::last_os_error,
                    std::io::Error::from_raw_os_error,
                ));
            }
            for (name, action) in parse_notify_records(
                buf,
                usize::try_from(completion.received).expect("Windows byte count fits usize"),
            ) {
                if let Ok(relative) = super::relative_from_notify_name(&name) {
                    deliver(relative, action);
                }
            }
            Ok(true)
        },
    )
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::mpsc, time::Duration};

    use sage_test_support::temp_dir::TestTempDir;

    use super::super::overlapped::ERROR_NOTIFY_ENUM_DIR;
    use super::*;

    fn change(action: u32, name: &str) -> Vec<u8> {
        let name = name
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let mut bytes = vec![0_u8; 12];
        bytes[4..8].copy_from_slice(&action.to_le_bytes());
        bytes[8..12].copy_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend(name);
        bytes
    }

    #[test]
    fn zero_byte_completion_is_overflow_resync() {
        assert!(overflow_watch_completion(1, 0, None));
        assert!(overflow_watch_completion(0, 0, Some(ERROR_NOTIFY_ENUM_DIR)));
        assert!(!overflow_watch_completion(1, 16, None));
        assert!(!overflow_watch_completion(0, 0, Some(5)));
    }

    #[test]
    fn parse_notify_records_reads_action_and_relative_name() {
        let added = change(1, "src\\main.ts");
        assert_eq!(
            parse_notify_records(&added, added.len()),
            vec![("src\\main.ts".into(), 1)]
        );
    }

    #[test]
    fn workspace_root_watch_reports_create_then_cancels() {
        let directory = TestTempDir::new("sage-workspace-notify");
        let cancel = Arc::new(WatchCancel::new());
        let (notices, received) = mpsc::sync_channel(64);
        let worker = std::thread::spawn({
            let directory = directory.to_path_buf();
            let cancel = Arc::clone(&cancel);
            move || {
                let handle = open_notify_directory(&directory)?;
                watch_opened_directory(&cancel, handle, |relative, action| {
                    let _ = notices.send((relative, action));
                })
            }
        });

        let saw_notice = (0..20).any(|index| {
            fs::write(directory.join(format!("notes-{index}.md")), "created").unwrap();
            received
                .recv_timeout(Duration::from_millis(150))
                .is_ok_and(|(relative, action)| relative.starts_with("notes-") && action == 1)
        });
        assert!(saw_notice, "a created file is reported");

        cancel.cancel();
        worker.join().unwrap().expect("a cancelled watch succeeds");
    }
}
