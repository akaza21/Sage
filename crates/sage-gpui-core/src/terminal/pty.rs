//! Local and remote `PtyClient` ownership, decoupled resize, and clean exit reaping (`#1417`, `#1438`).

#[path = "shell_access.rs"]
mod shell_access;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_runtime::TerminalStreamEvent;
use sage_remote_transport::session_terminals::TerminalResizeSender;
use sage_terminal::{TerminalHandle, TerminalScope};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::runtime::BackendRuntime;

pub(super) use self::shell_access::ShellAccess;
use super::cells::GridSize;
use super::remote_pty::{StreamToTab, open_remote_pty, pump_remote_output, spawn_remote_workers};

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;

enum LocalPtyCommand {
    Write(Vec<u8>),
    Resize(GridSize),
    ClearAtPrompt { rows: usize },
}

enum PtyBackend {
    Local {
        commands: mpsc::Sender<LocalPtyCommand>,
        access: ShellAccess,
        handle: TerminalHandle,
    },
    Remote {
        writes: mpsc::Sender<Vec<u8>>,
        resizes: Option<TerminalResizeSender>,
        runtime: BackendRuntime,
        host_id: HostId,
        handle: u64,
        stream: Mutex<Option<StreamToTab>>,
        output_rx: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
        ended_cleanly: Arc<AtomicBool>,
        echo_reset_flag: Arc<AtomicBool>,
    },
}

pub(super) struct PtyClient {
    backend: PtyBackend,
    cleared_rows: Arc<AtomicUsize>,
}

impl PtyClient {
    fn new_local(access: ShellAccess, handle: TerminalHandle) -> Self {
        let (commands, mut queue) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let cleared_rows = Arc::<AtomicUsize>::default();
        let (worker, cleared) = (access.clone(), cleared_rows.clone());
        access.runtime.tokio_handle().spawn(async move {
            let (terminals, scope) = (worker.runtime.engine().terminals(), &worker.scope);
            while let Some(command) = queue.recv().await {
                match command {
                    LocalPtyCommand::Write(bytes) => worker.write(handle, &bytes).await,
                    LocalPtyCommand::Resize(GridSize { cols, rows }) => {
                        _ = terminals.resize(&worker, scope, handle, cols, rows).await;
                    }
                    LocalPtyCommand::ClearAtPrompt { rows } => {
                        cleared.store(rows, Ordering::Release);
                        let cleared_ok = terminals.clear_at_prompt(&worker, scope, handle).await;
                        if !cleared_ok.unwrap_or_default() {
                            cleared.store(0, Ordering::Release);
                        }
                    }
                }
            }
        });
        Self {
            backend: PtyBackend::Local {
                commands,
                access,
                handle,
            },
            cleared_rows,
        }
    }

    fn new_remote(
        runtime: BackendRuntime,
        host_id: HostId,
        handle: u64,
        stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
    ) -> Self {
        let (output_tx, output_rx) = mpsc::channel(OUTPUT_CHANNEL_CAP);
        let echo_reset_flag = Arc::new(AtomicBool::new(false));
        let (writes, resizes) =
            spawn_remote_workers(&runtime, host_id, handle, Arc::clone(&echo_reset_flag));
        Self {
            backend: PtyBackend::Remote {
                writes,
                resizes,
                runtime,
                host_id,
                handle,
                stream: Mutex::new(stream.map(|stream| (stream, output_tx))),
                output_rx: Mutex::new(Some(output_rx)),
                ended_cleanly: Arc::new(AtomicBool::new(false)),
                echo_reset_flag,
            },
            cleared_rows: Arc::default(),
        }
    }

    pub(super) fn echo_reset_flag(&self) -> Option<Arc<AtomicBool>> {
        match &self.backend {
            PtyBackend::Local { .. } => None,
            PtyBackend::Remote {
                echo_reset_flag, ..
            } => Some(Arc::clone(echo_reset_flag)),
        }
    }

    pub(super) fn write_bytes(&self, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() {
            return true;
        }
        match &self.backend {
            PtyBackend::Local { commands, .. } => !matches!(
                commands.try_send(LocalPtyCommand::Write(bytes)),
                Err(mpsc::error::TrySendError::Full(_))
            ),
            PtyBackend::Remote { writes, .. } => !matches!(
                writes.try_send(bytes),
                Err(mpsc::error::TrySendError::Full(_))
            ),
        }
    }

    /// Sends resize immediately without blocking behind queued remote paste writes (`#1417`).
    pub(super) fn resize(&self, size: GridSize) {
        match &self.backend {
            PtyBackend::Local { commands, .. } => {
                _ = commands.try_send(LocalPtyCommand::Resize(size));
            }
            PtyBackend::Remote {
                resizes,
                runtime,
                host_id,
                handle,
                ..
            } => {
                if let Some(sender) = resizes {
                    sender.resize(size.cols, size.rows);
                } else {
                    let (rt, host_id, handle) = (runtime.clone(), *host_id, *handle);
                    runtime.tokio_handle().spawn(async move {
                        let _ = rt
                            .resize_terminal_for_host(host_id, handle, size.cols, size.rows)
                            .await;
                    });
                }
            }
        }
    }

    pub(super) fn clear_at_prompt(&self, above: usize) {
        if above > 0
            && let PtyBackend::Local { commands, .. } = &self.backend
        {
            _ = commands.try_send(LocalPtyCommand::ClearAtPrompt { rows: above + 1 });
        }
    }

    pub(super) fn take_cleared_rows(&self, scrolled_off: usize) -> usize {
        let take = |rows: usize| {
            let left = rows.saturating_sub(scrolled_off);
            Some(if left > 1 { left } else { 0 })
        };
        self.cleared_rows
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, take)
            .unwrap_or_default()
            .min(scrolled_off)
    }

    pub(super) fn read_output(&self) -> mpsc::Receiver<Vec<u8>> {
        match &self.backend {
            PtyBackend::Local { access, handle, .. } => {
                let (output, received) = mpsc::channel(OUTPUT_CHANNEL_CAP);
                let (access, handle) = (access.clone(), *handle);
                access.runtime.tokio_handle().spawn(async move {
                    let (terminals, mut cursor) = (access.runtime.engine().terminals(), 0);
                    while let Ok(page) = terminals
                        .read_output(&access, &access.scope, handle, cursor, true)
                        .await
                    {
                        cursor = page.next_cursor;
                        let is_unread =
                            !page.bytes.is_empty() && output.send(page.bytes).await.is_err();
                        if is_unread || page.exited {
                            return;
                        }
                    }
                });
                received
            }
            PtyBackend::Remote {
                runtime,
                host_id,
                handle,
                stream,
                output_rx,
                ended_cleanly,
                ..
            } => {
                let received = lock(output_rx).take().unwrap_or_else(|| mpsc::channel(1).1);
                let (runtime, host_id, handle) = (runtime.clone(), *host_id, *handle);
                let ended_cleanly = Arc::clone(ended_cleanly);
                let stream = lock(stream).take();
                runtime.tokio_handle().spawn(async move {
                    if let Some((stream_rx, output_tx)) = stream {
                        pump_remote_output(
                            runtime,
                            host_id,
                            handle,
                            stream_rx,
                            output_tx,
                            ended_cleanly,
                        )
                        .await;
                    }
                });
                received
            }
        }
    }
}

impl Drop for PtyClient {
    fn drop(&mut self) {
        match &self.backend {
            PtyBackend::Local { access, handle, .. } => {
                let (access, handle) = (access.clone(), *handle);
                access.runtime.tokio_handle().spawn(async move {
                    _ = access
                        .runtime
                        .engine()
                        .terminals()
                        .terminate_session(&access.scope, handle);
                });
            }
            PtyBackend::Remote {
                runtime,
                host_id,
                handle,
                ended_cleanly,
                ..
            } => {
                let (runtime, host_id, handle) = (runtime.clone(), *host_id, *handle);
                let skip_close_rpc = ended_cleanly.load(Ordering::Acquire);
                runtime.tokio_handle().spawn(async move {
                    if !skip_close_rpc {
                        runtime.close_terminal_for_host(host_id, handle).await;
                    }
                });
            }
        }
    }
}

pub(super) struct SpawnedShell {
    pub(super) host_id: HostId,
    pub(super) os_kind: RemoteOsKind,
    pub(super) pty: PtyClient,
    pub(super) shell_path: String,
    pub(super) folder: Option<RemotePath>,
}

pub(super) fn spawn_shell(
    access: ShellAccess,
    host_id: HostId,
    os_kind: RemoteOsKind,
    size: GridSize,
    shell: Option<String>,
) -> JoinHandle<Result<SpawnedShell, String>> {
    let runtime = access.runtime.clone();
    runtime.tokio_handle().spawn(async move {
        let (pty, shell_path, folder) = if host_id.is_local() {
            let terminals = access.runtime.engine().terminals();
            let created = terminals
                .create(
                    &access,
                    &access.scope,
                    size.cols,
                    size.rows,
                    shell.as_deref(),
                )
                .await
                .map_err(|error| error.to_string())?;
            let folder = access
                .first_folder()
                .and_then(|path| RemotePath::new(path.to_string_lossy().into_owned()).ok());
            (
                PtyClient::new_local(access.clone(), created.handle),
                created.shell_path,
                folder,
            )
        } else {
            let opened = open_remote_pty(
                &access.runtime,
                host_id,
                os_kind,
                access.scope.project.as_str(),
                size,
                shell,
            )
            .await?;
            (
                PtyClient::new_remote(
                    access.runtime.clone(),
                    host_id,
                    opened.handle,
                    opened.stream,
                ),
                opened.shell_path,
                opened.folder,
            )
        };
        let TerminalScope {
            project,
            generation,
            ..
        } = &access.scope;
        access
            .projects
            .authorize_host(host_id, project, *generation)
            .map_err(|_| "Project was removed or reloaded while starting shell.")?;
        Ok(SpawnedShell {
            host_id,
            os_kind,
            pty,
            shell_path,
            folder,
        })
    })
}
