use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alacritty_terminal::grid::{Dimensions as _, Grid};
use alacritty_terminal::term::cell::Cell;
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_core::text::clip_utf8;
use sage_domain::resource::ResourceRef;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    INPUT_BYTES, ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture, TerminalError,
    TerminalHandle, TerminalScope,
};
use sage_workspace::Workspace;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::runtime::{BackendEvent, BackendRuntime};

use super::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
use super::cells::GridSize;

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;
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
        let checked = self
            .runtime
            .resolve_resource_path_checked(project_id, folder, true);
        checked.ok().map(|(path, _)| path)
    }

    fn first_folder(&self) -> Option<PathBuf> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            self.chosen_folder(folder)
        } else if project_id == HOME_TERMINAL_PROJECT_ID {
            Some(self.home())
        } else {
            let workspace = self.runtime.primary_workspace(project_id).ok()?;
            Some(workspace.root().to_path_buf())
        }
    }

    fn launch_workspace(&self) -> Option<Workspace> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            let path = self.chosen_folder(folder)?;
            return Workspace::open(project_id, &folder.root_id, &path).ok();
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
            rest = tail;
            let terminals = self.runtime.terminals();
            match terminals
                .write_input(self, &self.scope, handle, chunk)
                .await
            {
                Ok(()) => {}
                Err(TerminalError::Ended) => return,
                Err(error) => {
                    self.runtime.emit(BackendEvent::Toast {
                        message: format!("Terminal write failed: {error}"),
                        is_error: true,
                    });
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
            self.projects.authorize(project, generation)?;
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

pub(super) struct PtyClient {
    commands: mpsc::Sender<PtyCommand>,
    access: ShellAccess,
    handle: TerminalHandle,
    cleared_rows: Arc<AtomicUsize>,
}

impl PtyClient {
    fn new(access: ShellAccess, handle: TerminalHandle) -> Self {
        let (commands, mut queue) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let cleared_rows = Arc::<AtomicUsize>::default();
        let (worker, cleared) = (access.clone(), cleared_rows.clone());
        access.runtime.tokio_handle().spawn(async move {
            let (terminals, scope) = (worker.runtime.terminals(), &worker.scope);
            while let Some(command) = queue.recv().await {
                match command {
                    PtyCommand::Write(bytes) => worker.write(handle, &bytes).await,
                    PtyCommand::Resize(GridSize { cols, rows }) => {
                        _ = terminals.resize(&worker, scope, handle, cols, rows).await;
                    }
                    PtyCommand::ClearAtPrompt { rows } => {
                        cleared.store(rows, Ordering::Release);
                        let is_cleared = terminals.clear_at_prompt(&worker, scope, handle).await;
                        if !is_cleared.unwrap_or_default() {
                            cleared.store(0, Ordering::Release);
                        }
                    }
                }
            }
        });
        Self {
            commands,
            access,
            handle,
            cleared_rows,
        }
    }

    pub(super) fn write_bytes(&self, bytes: Vec<u8>) -> bool {
        let sent = self.commands.try_send(PtyCommand::Write(bytes));
        !matches!(sent, Err(mpsc::error::TrySendError::Full(_)))
    }

    pub(super) fn resize(&self, size: GridSize) {
        _ = self.commands.try_send(PtyCommand::Resize(size));
    }

    pub(super) fn clear_at_prompt(&self, above: usize) {
        if above > 0 {
            let rows = above + 1;
            _ = self.commands.try_send(PtyCommand::ClearAtPrompt { rows });
        }
    }

    pub(super) fn take_cleared_rows(&self, grid: &Grid<Cell>) -> usize {
        let (scrolled_off, mut empty) = (grid.history_size(), 0);
        let oldest = grid.topmost_line();
        let take = |rows: usize| {
            let is_empty = |row: &usize| grid[oldest + *row].is_clear();
            empty = (0..rows.min(scrolled_off)).take_while(is_empty).count();
            let left = rows - empty;
            let is_waiting = empty == scrolled_off && left > 1;
            Some(if is_waiting { left } else { 0 })
        };
        _ = (self.cleared_rows).fetch_update(Ordering::AcqRel, Ordering::Acquire, take);
        empty
    }

    pub(super) fn read_output(&self) -> mpsc::Receiver<Vec<u8>> {
        let (output, received) = mpsc::channel(OUTPUT_CHANNEL_CAP);
        let (access, handle) = (self.access.clone(), self.handle);
        self.access.runtime.tokio_handle().spawn(async move {
            let (terminals, mut cursor) = (access.runtime.terminals(), 0);
            while let Ok(page) = terminals
                .read_output(&access, &access.scope, handle, cursor, true)
                .await
            {
                cursor = page.next_cursor;
                let is_unread = !page.bytes.is_empty() && output.send(page.bytes).await.is_err();
                if is_unread || page.exited {
                    return;
                }
            }
        });
        received
    }
}

impl Drop for PtyClient {
    fn drop(&mut self) {
        let (access, handle) = (self.access.clone(), self.handle);
        self.access.runtime.tokio_handle().spawn(async move {
            let terminals = access.runtime.terminals();
            _ = terminals.terminate_session(&access.scope, handle);
        });
    }
}

pub(super) struct SpawnedShell {
    pub(super) pty: PtyClient,
    pub(super) shell_path: String,
    pub(super) folder: Option<PathBuf>,
}

pub(super) fn spawn_shell(
    access: ShellAccess,
    size: GridSize,
    shell: Option<String>,
) -> JoinHandle<Result<SpawnedShell, String>> {
    let runtime = access.runtime.clone();
    runtime.tokio_handle().spawn(async move {
        let terminals = access.runtime.terminals();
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
        let pty = PtyClient::new(access.clone(), created.handle);
        let TerminalScope {
            project,
            generation,
            ..
        } = &access.scope;
        access
            .projects
            .authorize(project, *generation)
            .map_err(|_| "Project was removed or reloaded while starting shell.")?;
        Ok(SpawnedShell {
            pty,
            shell_path: created.shell_path,
            folder: access.first_folder(),
        })
    })
}
