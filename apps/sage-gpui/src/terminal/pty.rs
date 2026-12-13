//! Tokio PTY bridge between `sage_terminal::TerminalSessionPort` and GPUI `TerminalDock`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_ROWS, ProjectLeaseGuard, TerminalAuthority,
    TerminalAuthorityFuture, TerminalError, TerminalHandle, TerminalScope,
};
use tokio::sync::mpsc;

use crate::runtime::{BackendEvent, BackendRuntime};

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;
pub(super) const HOME_TERMINAL_PROJECT_ID: &str = "sage-home-terminal";
const HOME_TERMINAL_ROOT_ID: &str = "sage-home-root";

/// Shared active-project & generation guard enforced by `GpuiTerminalAuthority::lock_project`.
#[derive(Clone, Debug)]
pub struct TerminalProjectAuthority {
    inner: Arc<Mutex<(String, u64)>>,
}

impl TerminalProjectAuthority {
    pub fn new(initial_project_id: Option<&str>) -> Self {
        let project = initial_project_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(HOME_TERMINAL_PROJECT_ID)
            .to_owned();
        Self {
            inner: Arc::new(Mutex::new((project, 0))),
        }
    }

    /// Updates the active project, bumping the generation when the project changes.
    /// Returns `Some((project, generation))` when a switch occurred.
    pub fn sync_project(
        &self,
        next_project_id: Option<&str>,
    ) -> Option<(SageProjectId, ProjectGeneration)> {
        let target = next_project_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(HOME_TERMINAL_PROJECT_ID);
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.0 == target {
            return None;
        }
        guard.0 = target.to_owned();
        guard.1 = guard.1.saturating_add(1);
        let pid = SageProjectId::parse(guard.0.clone()).ok()?;
        let generation = ProjectGeneration::new(guard.1).ok()?;
        Some((pid, generation))
    }

    pub fn current_scope(&self) -> Result<TerminalScope, TerminalError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let project =
            SageProjectId::parse(guard.0.clone()).map_err(|_| TerminalError::InvalidScope)?;
        let generation =
            ProjectGeneration::new(guard.1).map_err(|_| TerminalError::InvalidScope)?;
        Ok(TerminalScope {
            project,
            generation,
            chat: None,
        })
    }

    pub fn authorize(
        &self,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let expected_gen =
            ProjectGeneration::new(guard.1).map_err(|_| TerminalError::InvalidScope)?;
        if guard.0 == project.as_str() && expected_gen == generation {
            Ok(())
        } else {
            Err(TerminalError::InvalidScope)
        }
    }
}

fn resolve_home_dir(fallback: &std::path::Path) -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("USERPROFILE") {
        let path = std::path::PathBuf::from(dir);
        if path.is_dir() {
            return path;
        }
    }
    if let Some(dir) = std::env::var_os("HOME") {
        let path = std::path::PathBuf::from(dir);
        if path.is_dir() {
            return path;
        }
    }
    fallback.to_path_buf()
}

pub(super) enum PtyChunk {
    Bytes(Vec<u8>),
    Ended,
}

pub(super) struct SpawnedSession {
    pub(super) scope: TerminalScope,
    pub(super) handle: TerminalHandle,
    pub(super) shell_name: String,
    pub(super) cols: u16,
    pub(super) rows: u16,
}

enum PtyCommand {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// Ordered, bounded async handle for writing VT bytes, resizing, and closing a PTY session.
pub(super) struct PtyClient {
    tx: mpsc::Sender<PtyCommand>,
    runtime: BackendRuntime,
    authority: TerminalProjectAuthority,
    scope: TerminalScope,
    handle: TerminalHandle,
    closed: Arc<AtomicBool>,
}

impl PtyClient {
    pub(super) fn spawn(
        runtime: BackendRuntime,
        authority: TerminalProjectAuthority,
        scope: TerminalScope,
        handle: TerminalHandle,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel(COMMAND_CHANNEL_CAP);
        let worker_runtime = runtime.clone();
        let worker_authority = authority.clone();
        let worker_scope = scope.clone();
        runtime.tokio_handle().spawn(async move {
            let auth = GpuiTerminalAuthority {
                runtime: worker_runtime.clone(),
                authority: worker_authority,
            };
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PtyCommand::Write(bytes) => {
                        write_bytes_chunked(&worker_runtime, &auth, &worker_scope, handle, bytes)
                            .await;
                    }
                    PtyCommand::Resize { cols, rows } => {
                        let cols = cols.clamp(1, MAX_COLUMNS);
                        let rows = rows.clamp(1, MAX_ROWS);
                        let _ = worker_runtime
                            .terminals()
                            .resize(&auth, &worker_scope, handle, cols, rows)
                            .await;
                    }
                }
            }
        });
        Self {
            tx,
            runtime,
            authority,
            scope,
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
        let authority = self.authority.clone();
        let scope = self.scope.clone();
        let handle = self.handle;
        self.runtime.tokio_handle().spawn(async move {
            let auth = GpuiTerminalAuthority {
                runtime: runtime.clone(),
                authority,
            };
            let _ = runtime.terminals().close(&auth, &scope, handle).await;
        });
    }
}

impl Drop for PtyClient {
    fn drop(&mut self) {
        self.close();
    }
}

struct GpuiTerminalAuthority {
    runtime: BackendRuntime,
    authority: TerminalProjectAuthority,
}

impl TerminalAuthority for GpuiTerminalAuthority {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        let auth = self.authority.clone();
        Box::pin(async move {
            auth.authorize(project, generation)?;
            Ok(Box::new(()) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        let runtime = self.runtime.clone();
        let auth = self.authority.clone();
        let project_id = scope.project.clone();
        let generation = scope.generation;
        Box::pin(async move {
            auth.authorize(&project_id, generation)?;
            let workspace = if project_id.as_str() == HOME_TERMINAL_PROJECT_ID {
                let home = resolve_home_dir(runtime.profile_dir());
                sage_workspace::Workspace::open(project_id.as_str(), HOME_TERMINAL_ROOT_ID, &home)
                    .map_err(|_| TerminalError::InvalidScope)?
            } else {
                match runtime.primary_workspace(project_id.as_str()) {
                    Ok(ws) => ws,
                    Err(_) => {
                        let home = resolve_home_dir(runtime.profile_dir());
                        sage_workspace::Workspace::open(
                            project_id.as_str(),
                            HOME_TERMINAL_ROOT_ID,
                            &home,
                        )
                        .map_err(|_| TerminalError::InvalidScope)?
                    }
                }
            };
            let root_id =
                SageRootId::parse(workspace.root_id()).map_err(|_| TerminalError::InvalidScope)?;
            let authority =
                ProjectRootAuthority::acquire(workspace, project_id, generation, root_id)
                    .map_err(|_| TerminalError::InvalidScope)?;
            Ok((Box::new(()) as ProjectLeaseGuard<'a>, authority))
        })
    }
}

pub(super) fn spawn_pty(
    runtime: BackendRuntime,
    authority: TerminalProjectAuthority,
    scope: TerminalScope,
    cols: u16,
    rows: u16,
) -> mpsc::Receiver<Result<SpawnedSession, String>> {
    let cols = cols.clamp(1, MAX_COLUMNS);
    let rows = rows.clamp(1, MAX_ROWS);
    let (tx, rx) = mpsc::channel(1);
    runtime.tokio_handle().spawn(async move {
        let auth = GpuiTerminalAuthority {
            runtime: runtime.clone(),
            authority,
        };
        let res = runtime
            .terminals()
            .create(&auth, &scope, cols, rows, None)
            .await
            .map(|created| SpawnedSession {
                scope,
                handle: created.handle,
                shell_name: short_shell_name(&created.shell_path),
                cols,
                rows,
            })
            .map_err(|err| err.to_string());
        let _ = tx.send(res).await;
    });
    rx
}

pub(super) fn spawn_output_reader(
    runtime: BackendRuntime,
    authority: TerminalProjectAuthority,
    scope: TerminalScope,
    handle: TerminalHandle,
) -> mpsc::Receiver<PtyChunk> {
    let (tx, rx) = mpsc::channel(OUTPUT_CHANNEL_CAP);
    runtime.tokio_handle().spawn(async move {
        let auth = GpuiTerminalAuthority {
            runtime: runtime.clone(),
            authority,
        };
        let mut cursor = 0_u64;
        loop {
            match runtime
                .terminals()
                .read_output(&auth, &scope, handle, cursor, true)
                .await
            {
                Ok(page) => {
                    cursor = page.next_cursor;
                    if !page.bytes.is_empty() && tx.send(PtyChunk::Bytes(page.bytes)).await.is_err()
                    {
                        break;
                    }
                    if page.exited {
                        let _ = tx.send(PtyChunk::Ended).await;
                        break;
                    }
                }
                Err(_) => {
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
    authority: &GpuiTerminalAuthority,
    scope: &TerminalScope,
    handle: TerminalHandle,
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
            .terminals()
            .write_input(authority, scope, handle, chunk)
            .await
        {
            if err != TerminalError::Ended {
                runtime.emit(BackendEvent::Toast {
                    message: format!("Terminal write failed: {err}"),
                    is_error: true,
                });
            }
            break;
        }
    }
}
