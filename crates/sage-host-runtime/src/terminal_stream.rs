//! PTY output pump, terminal CWD containment, and error mapping.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::HostRpcError;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture, TerminalError, TerminalHandle,
    TerminalScope,
};
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::Workspace;
use tokio::sync::{Notify, broadcast};

use crate::engine_state_types::{STREAM_CHUNK_BYTES, TerminalStreamEvent};
use crate::local_engine::LocalHostEngine;
use crate::pty_manager::PtyReplayRing;

pub(crate) const HOME_TERMINAL_PROJECT_ID: &str = "__home__";
const HOME_TERMINAL_ROOT_ID: &str = "sage-home-root";

pub(crate) struct HostTerminalAuthority {
    pub(crate) engine: Arc<LocalHostEngine>,
    pub(crate) cwd_override: Option<std::path::PathBuf>,
}

impl TerminalAuthority for HostTerminalAuthority {
    fn lock_project<'a>(
        &'a self,
        _project: &'a SageProjectId,
        _generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async { Ok(Box::new(()) as ProjectLeaseGuard<'a>) })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        let engine = Arc::clone(&self.engine);
        let project_id = scope.project.clone();
        let generation = scope.generation;
        let cwd_override = self.cwd_override.clone();
        Box::pin(async move {
            let workspace = if let Some(dir) = cwd_override {
                Workspace::open(project_id.as_str(), HOME_TERMINAL_ROOT_ID, &dir)
                    .map_err(|_| TerminalError::InvalidScope)?
            } else if project_id.as_str() == HOME_TERMINAL_PROJECT_ID {
                let home = resolve_home_dir(engine.profile_dir());
                Workspace::open(project_id.as_str(), HOME_TERMINAL_ROOT_ID, &home)
                    .map_err(|_| TerminalError::InvalidScope)?
            } else {
                match engine.primary_workspace(project_id.as_str()) {
                    Ok(ws) => ws,
                    Err(_) => {
                        let home = resolve_home_dir(engine.profile_dir());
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

#[expect(clippy::too_many_arguments, reason = "internal PTY stream pump wiring")]
pub(crate) fn spawn_pty_pump(
    engine: Arc<LocalHostEngine>,
    numeric_id: u64,
    scope: TerminalScope,
    handle: TerminalHandle,
    authority: Arc<dyn TerminalAuthority + Send + Sync>,
    credit: Arc<AtomicU64>,
    credit_notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    stream_tx: broadcast::Sender<TerminalStreamEvent>,
    replay: Arc<Mutex<PtyReplayRing>>,
) {
    engine.tokio_handle().spawn(async move {
        let mut cursor = 0_u64;
        let mut stream_seq = 0_u64;
        loop {
            if closed.load(Ordering::Acquire) {
                break;
            }
            while credit.load(Ordering::Acquire) == 0 {
                if closed.load(Ordering::Acquire) {
                    return;
                }
                credit_notify.notified().await;
            }
            match engine
                .terminals()
                .read_output(authority.as_ref(), &scope, handle, cursor, true)
                .await
            {
                Ok(page) => {
                    cursor = page.next_cursor;
                    let mut offset = 0usize;
                    while offset < page.bytes.len() {
                        if closed.load(Ordering::Acquire) {
                            return;
                        }
                        let avail = loop {
                            let c = credit.load(Ordering::Acquire);
                            if c > 0 {
                                break c;
                            }
                            if closed.load(Ordering::Acquire) {
                                return;
                            }
                            credit_notify.notified().await;
                        };
                        let take = (page.bytes.len() - offset)
                            .min(STREAM_CHUNK_BYTES)
                            .min(usize::try_from(avail).unwrap_or(usize::MAX));
                        if take == 0 {
                            continue;
                        }
                        credit.fetch_sub(take as u64, Ordering::AcqRel);
                        stream_seq += 1;
                        let chunk = page.bytes[offset..offset + take].to_vec();
                        replay
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(stream_seq, chunk.clone());
                        let _ = stream_tx.send(TerminalStreamEvent::Data { stream_seq, chunk });
                        offset += take;
                    }
                    if page.exited {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        engine
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&numeric_id);
        let _ = stream_tx.send(TerminalStreamEvent::Ended);
        engine.emit(HostEvent::TerminalEnded { handle: numeric_id });
    });
}

pub(crate) fn validate_terminal_cwd(
    engine: &LocalHostEngine,
    project_id: &str,
    cwd: &RemotePath,
) -> Option<std::path::PathBuf> {
    let candidate = Path::new(cwd.as_str()).canonicalize().ok()?;
    if !candidate.is_dir() {
        return None;
    }
    if project_id == HOME_TERMINAL_PROJECT_ID {
        let home = resolve_home_dir(engine.profile_dir()).canonicalize().ok()?;
        return candidate.starts_with(&home).then_some(candidate);
    }
    let roots = engine.database().root_records(project_id).ok()?;
    for root in roots {
        if let Ok(canon_root) = root.absolute_path.canonicalize()
            && candidate.starts_with(&canon_root)
        {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn resolve_home_dir(fallback: &Path) -> std::path::PathBuf {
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

pub(crate) fn map_terminal_error(err: TerminalError) -> HostRpcError {
    match err {
        TerminalError::Capacity => HostRpcError::CapacityExceeded {
            message: err.to_string(),
        },
        TerminalError::InvalidScope
        | TerminalError::InvalidDimensions
        | TerminalError::InvalidInput => HostRpcError::InvalidRequest {
            message: err.to_string(),
        },
        TerminalError::UnknownSession | TerminalError::Ended => HostRpcError::NotFound {
            message: err.to_string(),
        },
        TerminalError::Busy => HostRpcError::HostBusy {
            message: err.to_string(),
        },
        _ => HostRpcError::InvalidRequest {
            message: err.to_string(),
        },
    }
}
