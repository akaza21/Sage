use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};

use super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, WorkspaceNotifyError,
    apply_unwatch_if_generation,
    batch::NoticeSink,
    overlapped::{
        open_notify_directory, overflow_watch_completion, parse_notify_records,
        watch_directory_changes,
    },
    reject,
    watch::root_delivery,
};

const NOTIFY_BUFFER_BYTES: usize = 64 * 1024;

#[repr(C, align(8))]
struct NotifyBuffer([u8; NOTIFY_BUFFER_BYTES]);

pub(super) fn spawn_workspace_root_watch(
    sink: Arc<NoticeSink>,
    project_id: String,
    generation: u32,
    root_id: String,
    path: PathBuf,
    cancelled: Arc<AtomicBool>,
) -> Result<(), WorkspaceNotifyError> {
    let directory_handle =
        open_notify_directory(&path).map_err(|_| reject("notify-substituted"))?;
    let deliver = root_delivery(
        project_id.clone(),
        generation,
        root_id,
        &path,
        Arc::clone(&cancelled),
        sink,
    );
    std::thread::Builder::new()
        .name("sage-workspace-notify".into())
        .spawn(move || {
            let result = watch_opened_directory(&cancelled, directory_handle, deliver);
            if result.is_err() && !cancelled.load(Ordering::Acquire) {
                let _ = apply_unwatch_if_generation(&project_id, generation);
            }
        })
        .map(|_| ())
        .map_err(|_| reject("notify-substituted"))
}

#[cfg(test)]
fn run_workspace_root_watch(
    cancelled: &AtomicBool,
    directory: &std::path::Path,
    deliver: impl FnMut(String, u32),
) -> std::io::Result<()> {
    watch_opened_directory(cancelled, open_notify_directory(directory)?, deliver)
}

fn watch_opened_directory(
    cancelled: &AtomicBool,
    directory_handle: std::fs::File,
    mut deliver: impl FnMut(String, u32),
) -> std::io::Result<()> {
    let mut buffer = Box::new(NotifyBuffer([0; NOTIFY_BUFFER_BYTES]));
    let notify_filter =
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    watch_directory_changes(
        directory_handle,
        &mut buffer.0,
        true,
        notify_filter,
        cancelled,
        || {},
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
    use super::super::overlapped::ERROR_NOTIFY_ENUM_DIR;
    use super::*;
    use std::{
        fs,
        sync::mpsc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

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
        let directory = std::env::temp_dir().join(format!(
            "sage-workspace-notify-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time is after the Unix epoch")
                .as_nanos(),
        ));
        fs::create_dir(&directory).expect("create test directory");
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker_directory = directory.clone();
        let (notices, receive_notice) = mpsc::sync_channel(4);
        let (completed, receive_completion) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let result = run_workspace_root_watch(
                &worker_cancelled,
                &worker_directory,
                |relative, action| {
                    notices
                        .send((relative, action))
                        .expect("test receives watch notice")
                },
            );
            completed
                .send(result)
                .expect("test receives worker completion");
        });

        let mut saw_create = false;
        for index in 0..20 {
            fs::write(directory.join(format!("notes-{index}.md")), "created")
                .expect("create watched file");
            if receive_notice
                .recv_timeout(Duration::from_millis(150))
                .is_ok_and(|(relative, action)| relative.starts_with("notes-") && action == 1)
            {
                saw_create = true;
                break;
            }
        }
        assert!(saw_create, "root file create should be reported");

        cancelled.store(true, Ordering::Release);
        receive_completion
            .recv_timeout(Duration::from_secs(2))
            .expect("cancelled watch should stop promptly")
            .expect("cancelled watch should not fail");
        worker.join().expect("watch worker should not panic");
        fs::remove_dir_all(directory).expect("remove test directory");
    }
}
