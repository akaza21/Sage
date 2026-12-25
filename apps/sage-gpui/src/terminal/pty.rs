//! Tokio PTY bridge between `sage_terminal::TerminalSessionPort` and GPUI `TerminalDock`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_core::error::AppResult;
use sage_core::text::clip_utf8;
use sage_domain::resource::ResourceRef;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_ROWS, ProjectLeaseGuard, TerminalAuthority,
    TerminalAuthorityFuture, TerminalError, TerminalHandle, TerminalScope,
};
use sage_workspace::Workspace;
use tokio::sync::mpsc;

use crate::runtime::{BackendEvent, BackendRuntime};

use super::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};

const OUTPUT_CHANNEL_CAP: usize = 64;
const COMMAND_CHANNEL_CAP: usize = 64;
const HOME_TERMINAL_ROOT_ID: &str = "sage-home-root";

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
    pub(super) initial_cwd: Option<std::path::PathBuf>,
    pub(super) cols: u16,
    pub(super) rows: u16,
}

enum PtyCommand {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    ClearAtPrompt { rows: usize },
}

/// Ordered, bounded async handle for writing VT bytes, resizing, and closing a PTY session.
pub(super) struct PtyClient {
    tx: mpsc::Sender<PtyCommand>,
    runtime: BackendRuntime,
    authority: TerminalProjectAuthority,
    scope: TerminalScope,
    handle: TerminalHandle,
    closed: Arc<AtomicBool>,
    cleared_rows: Arc<AtomicUsize>,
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
        let cleared_rows = Arc::<AtomicUsize>::default();
        let worker_cleared_rows = cleared_rows.clone();
        runtime.tokio_handle().spawn(async move {
            let auth = GpuiTerminalAuthority {
                runtime: worker_runtime.clone(),
                authority: worker_authority,
                folder: None,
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
                    PtyCommand::ClearAtPrompt { rows } => {
                        worker_cleared_rows.store(rows, Ordering::Release);
                        let cleared = worker_runtime
                            .terminals()
                            .clear_at_prompt(&auth, &worker_scope, handle)
                            .await;
                        if !cleared.unwrap_or_default() {
                            worker_cleared_rows.store(0, Ordering::Release);
                        }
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
            cleared_rows,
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

    pub(super) fn clear_at_prompt(&self, above: usize) {
        if above > 0 && !self.closed.load(Ordering::Acquire) {
            let _ = (self.tx).try_send(PtyCommand::ClearAtPrompt { rows: above + 1 });
        }
    }

    pub(super) fn take_cleared_rows(&self, scrolled_off: usize) -> usize {
        let take = |rows: usize| {
            let left = rows.saturating_sub(scrolled_off);
            Some(if left > 1 { left } else { 0 })
        };
        let rows = (self.cleared_rows).fetch_update(Ordering::AcqRel, Ordering::Acquire, take);
        rows.unwrap_or_default().min(scrolled_off)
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
                folder: None,
            };
            if matches!(
                runtime.terminals().close(&auth, &scope, handle).await,
                Err(TerminalError::InvalidScope)
            ) {
                let _ = runtime.terminals().terminate_session(&scope, handle);
            }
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
    folder: Option<ResourceRef>,
}

fn folder_path(
    runtime: &BackendRuntime,
    project_id: &str,
    folder: &ResourceRef,
) -> AppResult<std::path::PathBuf> {
    let checked = runtime.resolve_resource_path_checked(project_id, folder, true);
    checked.map(|(path, _)| path)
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
        let folder = self.folder.clone();
        Box::pin(async move {
            auth.authorize(&project_id, generation)?;
            let workspace = if let Some(folder) = folder {
                folder_path(&runtime, project_id.as_str(), &folder)
                    .and_then(|path| Workspace::open(project_id.as_str(), &folder.root_id, &path))
                    .map_err(|_| TerminalError::InvalidScope)?
            } else if project_id.as_str() == HOME_TERMINAL_PROJECT_ID {
                let home = resolve_home_dir(runtime.profile_dir());
                Workspace::open(project_id.as_str(), HOME_TERMINAL_ROOT_ID, &home)
                    .map_err(|_| TerminalError::InvalidScope)?
            } else {
                match runtime.primary_workspace(project_id.as_str()) {
                    Ok(ws) => ws,
                    Err(_) => {
                        let home = resolve_home_dir(runtime.profile_dir());
                        Workspace::open(project_id.as_str(), HOME_TERMINAL_ROOT_ID, &home)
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

pub(super) fn terminate_spawned_session(
    runtime: BackendRuntime,
    scope: TerminalScope,
    handle: TerminalHandle,
) {
    runtime.tokio_handle().spawn(async move {
        let _ = runtime.terminals().terminate_session(&scope, handle);
    });
}

pub(super) fn spawn_pty(
    runtime: BackendRuntime,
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
        let auth = GpuiTerminalAuthority {
            runtime: runtime.clone(),
            authority: authority.clone(),
            folder: folder.clone(),
        };
        let created = match runtime
            .terminals()
            .create(&auth, &scope, cols, rows, shell_override.as_deref())
            .await
        {
            Ok(created) => created,
            Err(err) => {
                let _ = tx.send(Err(err.to_string())).await;
                return;
            }
        };
        if authority
            .authorize(&scope.project, scope.generation)
            .is_err()
        {
            let _ = runtime
                .terminals()
                .terminate_session(&scope, created.handle);
            let _ = tx
                .send(Err(
                    "Project was removed or reloaded while starting shell.".to_owned()
                ))
                .await;
            return;
        }
        let initial_cwd = if let Some(folder) = &folder {
            folder_path(&runtime, scope.project.as_str(), folder).ok()
        } else if scope.project.as_str() == HOME_TERMINAL_PROJECT_ID {
            Some(resolve_home_dir(runtime.profile_dir()))
        } else {
            runtime
                .primary_workspace(scope.project.as_str())
                .ok()
                .map(|ws| ws.root().to_path_buf())
        };
        let spawned = SpawnedSession {
            scope: scope.clone(),
            handle: created.handle,
            shell_name: short_shell_name(&created.shell_path),
            initial_cwd,
            cols,
            rows,
        };
        if tx.send(Ok(spawned)).await.is_err() {
            let _ = runtime
                .terminals()
                .terminate_session(&scope, created.handle);
        }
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
            folder: None,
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
            let end = clip_utf8(rest, INPUT_BYTES).len();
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
