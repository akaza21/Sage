use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_core::text::clip_utf8;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_runtime::TerminalStreamEvent;
use sage_terminal::{INPUT_BYTES, MAX_COLUMNS, MAX_ROWS};
use tokio::sync::{broadcast, mpsc};

use crate::runtime::{BackendEvent, BackendRuntime};

use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::cells::GridSize;

const BACKEND_HOME_PROJECT_ID: &str = "__home__";

pub(super) const REMOTE_DISCONNECTED_TERMINAL_NOTICE: &str =
    "\r\n\x1b[33m[Connection to remote computer is down. Waiting to reconnect…]\x1b[0m\r\n";

pub(super) type StreamToTab = (
    broadcast::Receiver<TerminalStreamEvent>,
    mpsc::Sender<Vec<u8>>,
);

pub(super) struct OpenedRemotePty {
    pub(super) handle: u64,
    pub(super) stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
    pub(super) shell_path: String,
    pub(super) folder: Option<RemotePath>,
}

pub(super) async fn open_remote_pty(
    runtime: &BackendRuntime,
    host_id: HostId,
    os_kind: RemoteOsKind,
    project_id: &str,
    size: GridSize,
    shell: Option<String>,
) -> Result<OpenedRemotePty, String> {
    let (cols, rows) = (
        size.cols.clamp(1, MAX_COLUMNS),
        size.rows.clamp(1, MAX_ROWS),
    );
    let pid = if project_id == HOME_TERMINAL_PROJECT_ID {
        BACKEND_HOME_PROJECT_ID.to_owned()
    } else {
        project_id.to_owned()
    };
    let (handle, folder, stream) = runtime
        .open_terminal_for_host(host_id, pid, None, cols, rows, None)
        .await?;
    let fallback = match os_kind {
        RemoteOsKind::Windows => "PowerShell",
        RemoteOsKind::Linux | RemoteOsKind::MacOs => "shell",
    };
    Ok(OpenedRemotePty {
        handle,
        stream,
        shell_path: shell.unwrap_or_else(|| fallback.to_owned()),
        folder,
    })
}

pub(super) async fn write_remote_chunked(
    runtime: &BackendRuntime,
    host_id: HostId,
    handle: u64,
    bytes: &[u8],
    disconnected_notified: &Arc<AtomicBool>,
    output: &mpsc::WeakSender<Vec<u8>>,
) {
    let text = String::from_utf8_lossy(bytes);
    let mut rest = text.as_ref();
    while !rest.is_empty() {
        let (chunk, tail) = rest.split_at(clip_utf8(rest, INPUT_BYTES).len());
        rest = tail;
        match runtime
            .write_terminal_for_host(host_id, handle, chunk.as_bytes().to_vec())
            .await
        {
            Ok(()) => {
                disconnected_notified.store(false, Ordering::Release);
            }
            Err(err) => {
                if !err.contains("ended")
                    && let Some(output) = output.upgrade()
                    && !disconnected_notified.swap(true, Ordering::AcqRel)
                {
                    let _ =
                        output.try_send(REMOTE_DISCONNECTED_TERMINAL_NOTICE.as_bytes().to_vec());
                }
                return;
            }
        }
    }
}

pub(super) async fn resize_remote(
    runtime: &BackendRuntime,
    host_id: HostId,
    handle: u64,
    size: GridSize,
) {
    let (cols, rows) = (
        size.cols.clamp(1, MAX_COLUMNS),
        size.rows.clamp(1, MAX_ROWS),
    );
    _ = runtime
        .resize_terminal_for_host(host_id, handle, cols, rows)
        .await;
}

pub(super) async fn pump_remote_output(
    runtime: BackendRuntime,
    host_id: HostId,
    handle: u64,
    mut stream_rx: broadcast::Receiver<TerminalStreamEvent>,
    disconnected_notified: Arc<AtomicBool>,
    output: mpsc::Sender<Vec<u8>>,
) {
    loop {
        match stream_rx.recv().await {
            Ok(TerminalStreamEvent::Data { chunk, .. }) => {
                disconnected_notified.store(false, Ordering::Release);
                let credit = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
                if !chunk.is_empty() && output.send(chunk).await.is_err() {
                    break;
                }
                if credit > 0 {
                    let _ = runtime.add_terminal_credit_for_host(host_id, handle, credit);
                }
            }
            Ok(TerminalStreamEvent::Ended) | Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                let notice = format!(
                    "\r\n\x1b[2m[terminal output lagged; {skipped} chunks omitted]\x1b[0m\r\n"
                );
                if output.send(notice.into_bytes()).await.is_err() {
                    break;
                }
            }
        }
    }
}

pub(super) fn toast_write_error(runtime: &BackendRuntime, error: impl std::fmt::Display) {
    runtime.emit(BackendEvent::Toast {
        message: format!("Terminal write failed: {error}"),
        is_error: true,
    });
}
