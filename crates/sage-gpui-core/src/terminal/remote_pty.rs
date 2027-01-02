//! Remote PTY transport glue: negotiated 64 KiB `WriteBatch` input (`#1417`), decoupled
//! watch-coalesced `Resize` (`#1417`), honest disconnect notice, and reliable batched credit
//! replenishment with idle residual flush (`#1418`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_protocol::rpc::MAX_REMOTE_WRITE_BATCH_BYTES;
use sage_host_runtime::TerminalStreamEvent;
use sage_remote_transport::session_terminals::{
    TERMINAL_CREDIT_BATCH_BYTES, TerminalResizeSender, spawn_dynamic_terminal_resize_coalescer,
};
use tokio::sync::{broadcast, mpsc};

use crate::runtime::{BackendEvent, BackendRuntime};

use super::cells::GridSize;

const CREDIT_IDLE_FLUSH_INTERVAL: Duration = Duration::from_millis(10);
const CREDIT_RETRY_MAX_INTERVAL: Duration = Duration::from_millis(500);
const DISCONNECTED_INPUT_NOTICE: &str = "Connection lost during terminal input; some typed or pasted text may not have reached the remote shell.";

pub(super) struct RemoteOpened {
    pub(super) handle: u64,
    pub(super) shell_path: String,
    pub(super) folder: Option<RemotePath>,
    pub(super) stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
}

pub(super) type StreamToTab = (
    broadcast::Receiver<TerminalStreamEvent>,
    mpsc::Sender<Vec<u8>>,
);

pub(super) fn toast_write_error(runtime: &BackendRuntime, error: impl std::fmt::Display) {
    runtime.emit(BackendEvent::Toast {
        message: format!("Terminal input failed: {error}"),
        is_error: true,
    });
}

pub(super) async fn open_remote_pty(
    runtime: &BackendRuntime,
    host_id: HostId,
    os_kind: RemoteOsKind,
    project_id: &str,
    size: GridSize,
    shell: Option<String>,
) -> Result<RemoteOpened, String> {
    let cwd = runtime
        .fetch_project_root_paths_for_host(host_id, project_id)
        .await
        .ok()
        .and_then(|roots| roots.into_iter().next().map(|(_, path)| path));
    let (handle, opened_cwd, stream) = runtime
        .open_terminal_for_host(
            host_id,
            project_id.to_owned(),
            cwd,
            size.cols,
            size.rows,
            shell,
        )
        .await
        .map_err(|e| e.public_message())?;
    let shell_path = match os_kind {
        RemoteOsKind::Windows => "powershell.exe".to_owned(),
        RemoteOsKind::MacOs | RemoteOsKind::Linux => "sh".to_owned(),
    };
    Ok(RemoteOpened {
        handle,
        shell_path,
        folder: opened_cwd,
        stream,
    })
}

/// Spawns the decoupled remote write worker (batching queued writes up to 64 KiB and
/// discarding unsent bytes honestly on disconnect) and independent coalesced resize sender
/// resolving the live `RemoteHostSession` dynamically across manual reconnects (`#1417`).
pub(super) fn spawn_remote_workers(
    runtime: &BackendRuntime,
    host_id: HostId,
    handle: u64,
    echo_reset_flag: Arc<AtomicBool>,
) -> (mpsc::Sender<Vec<u8>>, Option<TerminalResizeSender>) {
    let (write_tx, mut write_rx) = mpsc::channel::<Vec<u8>>(64);
    let worker_rt = runtime.clone();
    runtime.tokio_handle().spawn(async move {
        let mut notified_disconnect = false;
        while let Some(mut batch) = write_rx.recv().await {
            while batch.len() < MAX_REMOTE_WRITE_BATCH_BYTES {
                match write_rx.try_recv() {
                    Ok(more) => batch.extend_from_slice(&more),
                    Err(_) => break,
                }
            }
            if batch.is_empty() {
                continue;
            }
            if worker_rt
                .write_terminal_input_for_host(host_id, handle, &batch)
                .await
                .is_err()
            {
                // Discard queued unsent input — never silently resend after reconnect (#1417).
                while write_rx.try_recv().is_ok() {}
                echo_reset_flag.store(true, Ordering::Release);
                if !notified_disconnect {
                    notified_disconnect = true;
                    worker_rt.emit(BackendEvent::Toast {
                        message: DISCONNECTED_INPUT_NOTICE.to_owned(),
                        is_error: true,
                    });
                }
            } else {
                notified_disconnect = false;
            }
        }
    });

    let resize_sender = match host_id {
        HostId::Remote(iid) => {
            let resize_rt = runtime.clone();
            let wait_rt = runtime.clone();
            Some(spawn_dynamic_terminal_resize_coalescer(
                &runtime.tokio_handle(),
                move |cols, rows| {
                    let rt = resize_rt.clone();
                    async move { rt.resize_remote_terminal_rpc(iid, handle, cols, rows).await }
                },
                move || {
                    let rt = wait_rt.clone();
                    async move { rt.wait_remote_host_connected(iid).await }
                },
            ))
        }
        HostId::Local => None,
    };
    (write_tx, resize_sender)
}

/// Pumps remote PTY output into the terminal tab using reliable batched credit replenishment
/// resolved dynamically through `BackendRuntime` (surviving manual disconnect/reconnect) with
/// a 10 ms idle flush so small residual tails never cause stuck credits (`#1418`).
pub(super) async fn pump_remote_output(
    runtime: BackendRuntime,
    host_id: HostId,
    handle: u64,
    mut stream: broadcast::Receiver<TerminalStreamEvent>,
    output_tx: mpsc::Sender<Vec<u8>>,
    ended_cleanly: Arc<AtomicBool>,
) {
    let mut unacked: u32 = 0;
    let mut flush_delay = CREDIT_IDLE_FLUSH_INTERVAL;

    loop {
        let next = if unacked > 0 {
            tokio::select! {
                biased;
                ev = stream.recv() => Some(ev),
                () = tokio::time::sleep(flush_delay) => None,
            }
        } else {
            Some(stream.recv().await)
        };

        match next {
            None => {
                flush_credit(&runtime, host_id, handle, &mut unacked, &mut flush_delay).await;
            }
            Some(Ok(TerminalStreamEvent::Data { chunk, .. })) => {
                let len = chunk.len();
                if output_tx.send(chunk).await.is_err() {
                    return;
                }
                unacked = unacked.saturating_add(u32::try_from(len).unwrap_or(u32::MAX));
                flush_delay = CREDIT_IDLE_FLUSH_INTERVAL;
                if unacked >= TERMINAL_CREDIT_BATCH_BYTES {
                    flush_credit(&runtime, host_id, handle, &mut unacked, &mut flush_delay).await;
                }
            }
            Some(Ok(TerminalStreamEvent::Ended)) => {
                ended_cleanly.store(true, Ordering::Release);
                return;
            }
            Some(Err(broadcast::error::RecvError::Lagged(_))) => {
                if output_tx
                    .send(b"\r\n[Terminal output lagged]\r\n".to_vec())
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Some(Err(broadcast::error::RecvError::Closed)) => return,
        }
    }
}

async fn flush_credit(
    runtime: &BackendRuntime,
    host_id: HostId,
    handle: u64,
    unacked: &mut u32,
    flush_delay: &mut Duration,
) {
    if *unacked == 0 {
        return;
    }
    let amount = std::mem::take(unacked);
    if runtime
        .add_terminal_credit_reliable_for_host(host_id, handle, amount)
        .await
        .is_ok()
    {
        *flush_delay = CREDIT_IDLE_FLUSH_INTERVAL;
    } else {
        *unacked = amount;
        *flush_delay = (*flush_delay * 2).min(CREDIT_RETRY_MAX_INTERVAL);
    }
}
