use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_core::sync::lock;
use sage_core::text::clip_utf8;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_host_runtime::TerminalStreamEvent;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    INPUT_BYTES, ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture, TerminalError,
    TerminalHandle, TerminalScope,
};
use sage_workspace::Workspace;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::runtime::BackendRuntime;

use super::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
use super::cells::GridSize;
use super::remote_pty::{
    open_remote_pty, pump_remote_output, resize_remote, toast_write_error, write_remote_chunked,
};

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;
const INPUT_PAUSE: Duration = Duration::from_millis(20);
const HOME_TERMINAL_ROOT_ID: &str = "sage-home-root";

enum PtyCommand {
    Write(Vec<u8>),
    Resize(GridSize),
    ClearAtPrompt { rows: usize },
}

#[derive(Clone)]
pub(super) struct ShellAccess {
    pub(super) runtime: BackendRuntime,
    pub(super) projects: TerminalProjectAuthority,
    pub(super) scope: TerminalScope,
    pub(super) folder: Option<ResourceRef>,
}

impl ShellAccess {
    fn home(&self) -> PathBuf {
        std::env::home_dir()
            .filter(|home| home.is_dir())
            .unwrap_or_else(|| self.runtime.profile_dir().to_path_buf())
    }

    fn chosen_folder(&self, folder: &ResourceRef) -> Option<PathBuf> {
        let project_id = self.scope.project.as_str();
        self.runtime
            .resolve_resource_path_checked(project_id, folder, true)
            .ok()
            .map(|(path, _)| path)
    }

    fn first_folder(&self) -> Option<PathBuf> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            self.chosen_folder(folder)
        } else if project_id == HOME_TERMINAL_PROJECT_ID {
            Some(self.home())
        } else {
            Some(
                self.runtime
                    .primary_workspace(project_id)
                    .ok()?
                    .root()
                    .to_path_buf(),
            )
        }
    }

    fn launch_workspace(&self) -> Option<Workspace> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            return Workspace::open(project_id, &folder.root_id, &self.chosen_folder(folder)?).ok();
        }
        self.runtime
            .primary_workspace(project_id)
            .or_else(|_| Workspace::open(project_id, HOME_TERMINAL_ROOT_ID, &self.home()))
            .ok()
    }

    async fn write(&self, handle: TerminalHandle, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut rest = text.as_ref();
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(clip_utf8(rest, INPUT_BYTES).len());
            match self
                .runtime
                .engine()
                .terminals()
                .write_input(self, &self.scope, handle, chunk)
                .await
            {
                Ok(()) => rest = tail,
                Err(TerminalError::Busy) => tokio::time::sleep(INPUT_PAUSE).await,
                Err(TerminalError::Ended | TerminalError::UnknownSession) => return,
                Err(error) => {
                    toast_write_error(&self.runtime, error);
                    return;
                }
            }
        }
    }
}

impl TerminalAuthority for ShellAccess {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async move {
            self.projects
                .authorize_host(HostId::Local, project, generation)?;
            Ok(Box::new(()) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        Box::pin(async move {
            let (project, generation) = (scope.project.clone(), scope.generation);
            let lease = self.lock_project(&scope.project, generation).await?;
            let root = self.launch_workspace().and_then(|workspace| {
                let root_id = SageRootId::parse(workspace.root_id()).ok()?;
                ProjectRootAuthority::acquire(workspace, project, generation, root_id).ok()
            });
            Ok((lease, root.ok_or(TerminalError::InvalidScope)?))
        })
    }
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
                    PtyCommand::Write(bytes) => worker.write(handle, &bytes).await,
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
            cleared_rows: Arc::default(),
        }
    }

    pub(super) fn write_bytes(&self, bytes: Vec<u8>) -> bool {
        bytes.is_empty()
            || !matches!(
                self.commands.try_send(PtyCommand::Write(bytes)),
                Err(mpsc::error::TrySendError::Full(_))
            )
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
