use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_runtime::TerminalStreamEvent;
use sage_terminal::{CTRL_C, TerminalHandle, TerminalScope};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::runtime::BackendRuntime;

use super::cells::GridSize;
use super::remote_pty::{open_remote_pty, pump_remote_output, resize_remote, write_remote_chunked};
use super::shell_access::ShellAccess;

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;

enum PtyCommand {
    Write(Vec<u8>),
    Resize(GridSize),
    ClearAtPrompt { rows: usize },
}

enum PtyBackend {
    Local {
        access: ShellAccess,
        handle: TerminalHandle,
    },
    Remote {
        runtime: BackendRuntime,
        host_id: HostId,
        handle: u64,
        stream: Mutex<Option<broadcast::Receiver<TerminalStreamEvent>>>,
        output_tx: mpsc::Sender<Vec<u8>>,
        output_rx: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
        disconnected_notified: Arc<AtomicBool>,
    },
}

pub(super) struct PtyClient {
    commands: mpsc::Sender<PtyCommand>,
    backend: PtyBackend,
    interrupts: Arc<AtomicUsize>,
    cleared_rows: Arc<AtomicUsize>,
}

impl PtyClient {
    fn new_local(access: ShellAccess, handle: TerminalHandle) -> Self {
        let (commands, mut queue) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let cleared_rows = Arc::<AtomicUsize>::default();
        let (worker, cleared) = (access.clone(), cleared_rows.clone());
        let interrupts = Arc::<AtomicUsize>::default();
        let waiting = interrupts.clone();
        access.runtime.tokio_handle().spawn(async move {
            let (terminals, scope) = (worker.runtime.engine().terminals(), &worker.scope);
            while let Some(command) = queue.recv().await {
                match command {
                    PtyCommand::Write(bytes) => {
                        worker.write(handle, &bytes, &waiting).await;
                        if bytes == CTRL_C {
                            waiting.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    PtyCommand::Resize(GridSize { cols, rows }) => {
                        _ = terminals.resize(&worker, scope, handle, cols, rows).await;
                    }
                    PtyCommand::ClearAtPrompt { rows } => {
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
            commands,
            backend: PtyBackend::Local { access, handle },
            interrupts,
            cleared_rows,
        }
    }

    fn new_remote(
        runtime: BackendRuntime,
        host_id: HostId,
        handle: u64,
        stream: Option<broadcast::Receiver<TerminalStreamEvent>>,
    ) -> Self {
        let (commands, mut queue) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let (output_tx, output_rx) = mpsc::channel(OUTPUT_CHANNEL_CAP);
        let disconnected_notified = Arc::new(AtomicBool::new(false));
        let worker_runtime = runtime.clone();
        let worker_tx = output_tx.clone();
        let worker_flag = Arc::clone(&disconnected_notified);
        runtime.tokio_handle().spawn(async move {
            while let Some(command) = queue.recv().await {
                match command {
                    PtyCommand::Write(bytes) => {
                        write_remote_chunked(
                            &worker_runtime,
                            host_id,
                            handle,
                            &bytes,
                            &worker_flag,
                            &worker_tx,
                        )
                        .await;
                    }
                    PtyCommand::Resize(size) => {
                        resize_remote(&worker_runtime, host_id, handle, size).await;
                    }
                    PtyCommand::ClearAtPrompt { .. } => {}
                }
            }
        });
        Self {
            commands,
            backend: PtyBackend::Remote {
                runtime,
                host_id,
                handle,
                stream: Mutex::new(stream),
                output_tx,
                output_rx: Mutex::new(Some(output_rx)),
                disconnected_notified,
            },
            interrupts: Arc::default(),
            cleared_rows: Arc::default(),
        }
    }

    pub(super) fn write_bytes(&self, bytes: Vec<u8>) -> bool {
        let is_interrupt = bytes == CTRL_C;
        if is_interrupt {
            self.interrupts.fetch_add(1, Ordering::AcqRel);
        }
        let is_full = !bytes.is_empty()
            && matches!(
                self.commands.try_send(PtyCommand::Write(bytes)),
                Err(mpsc::error::TrySendError::Full(_))
            );
        if is_full && is_interrupt {
            self.interrupts.fetch_sub(1, Ordering::AcqRel);
        }
        !is_full
    }

    pub(super) fn resize(&self, size: GridSize) {
        _ = self.commands.try_send(PtyCommand::Resize(size));
    }

    pub(super) fn clear_at_prompt(&self, above: usize) {
        if above > 0 && matches!(self.backend, PtyBackend::Local { .. }) {
            _ = self
                .commands
                .try_send(PtyCommand::ClearAtPrompt { rows: above + 1 });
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
            PtyBackend::Local { access, handle } => {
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
                output_tx,
                output_rx,
                disconnected_notified,
            } => {
                let received = lock(output_rx).take().unwrap_or_else(|| mpsc::channel(1).1);
                let (runtime, host_id, handle) = (runtime.clone(), *host_id, *handle);
                let stream = lock(stream).take();
                let output_tx = output_tx.clone();
                let flag = Arc::clone(disconnected_notified);
                runtime.tokio_handle().spawn(async move {
                    if let Some(stream_rx) = stream {
                        pump_remote_output(runtime, host_id, handle, stream_rx, flag, output_tx)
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
            PtyBackend::Local { access, handle } => {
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
                ..
            } => {
                let (runtime, host_id, handle) = (runtime.clone(), *host_id, *handle);
                runtime.tokio_handle().spawn(async move {
                    _ = runtime.close_terminal_for_host(host_id, handle).await;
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
