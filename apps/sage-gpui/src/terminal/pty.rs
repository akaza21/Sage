//! Host-agnostic PTY bridge routing spawn, input, resize, close, and credit-bounded
//! output streams through `BackendRuntime` (`HostBackend::open_terminal_stream`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_runtime::TerminalStreamEvent;
use sage_terminal::{INPUT_BYTES, MAX_COLUMNS, MAX_ROWS, TerminalScope};
use tokio::sync::{broadcast, mpsc};

use crate::runtime::{BackendEvent, BackendRuntime};

use super::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;
const BACKEND_HOME_PROJECT_ID: &str = "__home__";

pub(super) enum PtyChunk {
    Bytes(Vec<u8>),
    Ended,
}

pub(super) struct SpawnedSession {
    pub(super) scope: TerminalScope,
    pub(super) host_id: HostId,
    pub(super) os_kind: RemoteOsKind,
    pub(super) handle: u64,
    pub(super) shell_name: String,
    pub(super) initial_cwd: Option<RemotePath>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
}

enum PtyCommand {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// Ordered, bounded async handle for writing VT bytes, resizing, and closing a host PTY session.
pub(super) struct PtyClient {
    tx: mpsc::Sender<PtyCommand>,
    runtime: BackendRuntime,
    host_id: HostId,
    handle: u64,
    closed: Arc<AtomicBool>,
}

impl PtyClient {
    pub(super) fn spawn(runtime: BackendRuntime, host_id: HostId, handle: u64) -> Self {
        let (tx, mut rx) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let worker_runtime = runtime.clone();
        runtime.tokio_handle().spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PtyCommand::Write(bytes) => {
                        write_bytes_chunked(&worker_runtime, host_id, handle, bytes).await;
                    }
                    PtyCommand::Resize { cols, rows } => {
                        let cols = cols.clamp(1, MAX_COLUMNS);
                        let rows = rows.clamp(1, MAX_ROWS);
                        let _ = worker_runtime
                            .resize_terminal_for_host(host_id, handle, cols, rows)
                            .await;
                    }
                }
            }
        });
        Self {
            tx,
            runtime,
            host_id,
            handle,
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn write_bytes(&self, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() || self.closed.load(Ordering::Acquire) {
            return true;
        }
        !matches!(
            self.tx.try_send(PtyCommand::Write(bytes)),
            Err(mpsc::error::TrySendError::Full(_))
        )
    }

    pub(super) fn resize(&self, rows: u16, cols: u16) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let _ = self.tx.try_send(PtyCommand::Resize { cols, rows });
    }

    pub(super) fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let runtime = self.runtime.clone();
        let host_id = self.host_id;
        let handle = self.handle;
        self.runtime.tokio_handle().spawn(async move {
            let _ = runtime.close_terminal_for_host(host_id, handle).await;
        });
    }
}

impl Drop for PtyClient {
    fn drop(&mut self) {
        self.close();
    }
}

pub(super) fn terminate_spawned_session(runtime: BackendRuntime, host_id: HostId, handle: u64) {
    runtime.tokio_handle().spawn(async move {
        let _ = runtime.close_terminal_for_host(host_id, handle).await;
    });
}

fn resolve_folder_cwd(
    runtime: &BackendRuntime,
    host_id: HostId,
    os_kind: RemoteOsKind,
    project_id: &str,
    folder: &ResourceRef,
) -> Option<RemotePath> {
    if !host_id.is_local() {
        return None;
    }
    let root = runtime.project_root_path(project_id, &folder.root_id)?;
    let base = RemotePath::new(root.to_string_lossy().into_owned()).ok()?;
    if folder.relative_path.is_empty() {
        Some(base)
    } else {
        base.join_display(os_kind, &folder.relative_path).ok()
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "host-scoped terminal spawn requires host identity, OS, authority, and geometry"
)]
pub(super) fn spawn_pty(
    runtime: BackendRuntime,
    host_id: HostId,
    os_kind: RemoteOsKind,
    authority: TerminalProjectAuthority,
    scope: TerminalScope,
    cols: u16,
    rows: u16,
    shell_override: Option<String>,
    folder: Option<ResourceRef>,
) -> mpsc::Receiver<Result<SpawnedSession, String>> {
    let cols = cols.clamp(1, MAX_COLUMNS);
    let rows = rows.clamp(1, MAX_ROWS);
    let (tx, rx) = mpsc::channel(1);
    runtime.tokio_handle().spawn(async move {
        let backend_pid = if scope.project.as_str() == HOME_TERMINAL_PROJECT_ID {
            BACKEND_HOME_PROJECT_ID.to_owned()
        } else {
            scope.project.as_str().to_owned()
        };
        let cwd = folder.as_ref().and_then(|f| {
            resolve_folder_cwd(&runtime, host_id, os_kind, scope.project.as_str(), f)
        });
        let (handle, initial_cwd, stream) = match runtime
            .open_terminal_for_host(host_id, backend_pid, cwd, cols, rows, None)
            .await
        {
            Ok(opened) => opened,
            Err(err) => {
                let _ = tx.send(Err(err)).await;
                return;
            }
        };
        if authority
            .authorize_host(host_id, &scope.project, scope.generation)
            .is_err()
        {
            let _ = runtime.close_terminal_for_host(host_id, handle).await;
            let _ = tx
                .send(Err(
                    "Project was removed or reloaded while starting shell.".to_owned()
                ))
                .await;
            return;
        }
        let default_shell = match os_kind {
            RemoteOsKind::Windows => "PowerShell",
            RemoteOsKind::Linux | RemoteOsKind::MacOs => "shell",
        };
        let shell_name = shell_override
            .as_deref()
            .map(short_shell_name)
            .unwrap_or_else(|| default_shell.to_owned());
        let spawned = SpawnedSession {
            scope: scope.clone(),
            host_id,
            os_kind,
            handle,
            shell_name,
            initial_cwd,
            cols,
            rows,
            stream,
        };
        if tx.send(Ok(spawned)).await.is_err() {
            let _ = runtime.close_terminal_for_host(host_id, handle).await;
        }
    });
    rx
}

pub(super) fn spawn_output_reader(
    runtime: BackendRuntime,
    host_id: HostId,
    handle: u64,
    stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
) -> mpsc::Receiver<PtyChunk> {
    let (tx, rx) = mpsc::channel(OUTPUT_CHANNEL_CAP);
    runtime.tokio_handle().spawn(async move {
        let Some(mut stream_rx) = stream else {
            let _ = tx.send(PtyChunk::Ended).await;
            return;
        };
        loop {
            match stream_rx.recv().await {
                Ok(TerminalStreamEvent::Data { chunk, .. }) => {
                    let credit = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
                    if !chunk.is_empty() && tx.send(PtyChunk::Bytes(chunk)).await.is_err() {
                        break;
                    }
                    if credit > 0 {
                        let _ = runtime.add_terminal_credit_for_host(host_id, handle, credit);
                    }
                }
                Ok(TerminalStreamEvent::Ended) => {
                    let _ = tx.send(PtyChunk::Ended).await;
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    let _ = tx.send(PtyChunk::Ended).await;
                    break;
                }
            }
        }
    });
    rx
}

fn short_shell_name(shell_path: &str) -> String {
    let base = shell_path
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("shell");
    base.strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base)
        .to_owned()
}

async fn write_bytes_chunked(
    runtime: &BackendRuntime,
    host_id: HostId,
    handle: u64,
    bytes: Vec<u8>,
) {
    let text = match String::from_utf8(bytes) {
        Ok(valid) => valid,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    };
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let split_at = if rest.len() <= INPUT_BYTES {
            rest.len()
        } else {
            let mut end = INPUT_BYTES;
            while end > 0 && !rest.is_char_boundary(end) {
                end -= 1;
            }
            end.max(1)
        };
        let (chunk, tail) = rest.split_at(split_at);
        rest = tail;
        if let Err(err) = runtime
            .write_terminal_for_host(host_id, handle, chunk.as_bytes().to_vec())
            .await
        {
            if !err.contains("ended") {
                runtime.emit(BackendEvent::Toast {
                    message: format!("Terminal write failed: {err}"),
                    is_error: true,
                });
            }
            break;
        }
    }
}
