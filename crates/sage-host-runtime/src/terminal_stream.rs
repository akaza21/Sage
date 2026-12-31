//! PTY output pump, credit wait without lost wakeups, exited-shell teardown (`#1418`, `#1438`),
//! terminal CWD containment, and error mapping.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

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
use crate::pty_manager::{PtyFlowStats, PtyReplayRing};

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

async fn wait_for_credit_or_close(
    credit: &AtomicU64,
    credit_notify: &Notify,
    closed: &AtomicBool,
    flow_stats: &PtyFlowStats,
) -> Option<u64> {
    let mut starved_since: Option<Instant> = None;
    loop {
        if closed.load(Ordering::Acquire) {
            return None;
        }
        let avail = credit.load(Ordering::Acquire);
        if avail > 0 {
            if let Some(since) = starved_since {
                flow_stats.record_starvation(since.elapsed());
            }
            return Some(avail);
        }
        if starved_since.is_none() {
            starved_since = Some(Instant::now());
            flow_stats.starvation_events.fetch_add(1, Ordering::Relaxed);
        }
        // Register the waiter BEFORE re-checking `closed` and `credit` so concurrent
        // `add_credit` / `close_and_release_buffers` notifications cannot be lost (#1418).
        let notified = credit_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if closed.load(Ordering::Acquire) {
            return None;
        }
        if credit.load(Ordering::Acquire) > 0 {
            continue;
        }
        notified.await;
    }
}

pub(crate) struct PtyPumpSpec {
    pub(crate) numeric_id: u64,
    pub(crate) scope: TerminalScope,
    pub(crate) handle: TerminalHandle,
    pub(crate) authority: Arc<dyn TerminalAuthority + Send + Sync>,
    pub(crate) credit: Arc<AtomicU64>,
    pub(crate) credit_notify: Arc<Notify>,
    pub(crate) closed: Arc<AtomicBool>,
    pub(crate) stream_tx: broadcast::Sender<TerminalStreamEvent>,
    pub(crate) replay: Arc<Mutex<PtyReplayRing>>,
    pub(crate) flow_stats: Arc<PtyFlowStats>,
}

pub(crate) fn spawn_pty_pump(engine: Arc<LocalHostEngine>, spec: PtyPumpSpec) {
    engine.tokio_handle().spawn(async move {
        let mut cursor = 0_u64;
        let mut stream_seq = 0_u64;
        let mut exited_naturally = false;
        'pump: loop {
            if wait_for_credit_or_close(
                &spec.credit,
                &spec.credit_notify,
                &spec.closed,
                &spec.flow_stats,
            )
            .await
            .is_none()
            {
                break 'pump;
            }
            match engine
                .terminals()
                .read_output(
                    spec.authority.as_ref(),
                    &spec.scope,
                    spec.handle,
                    cursor,
                    true,
                )
                .await
            {
                Ok(page) => {
                    cursor = page.next_cursor;
                    let mut offset = 0usize;
                    while offset < page.bytes.len() {
                        let Some(avail) = wait_for_credit_or_close(
                            &spec.credit,
                            &spec.credit_notify,
                            &spec.closed,
                            &spec.flow_stats,
                        )
                        .await
                        else {
                            break 'pump;
                        };
                        let take = (page.bytes.len() - offset)
                            .min(STREAM_CHUNK_BYTES)
                            .min(usize::try_from(avail).unwrap_or(usize::MAX));
                        if take == 0 {
                            continue;
                        }
                        spec.credit.fetch_sub(take as u64, Ordering::AcqRel);
                        spec.flow_stats
                            .bytes_sent
                            .fetch_add(take as u64, Ordering::Relaxed);
                        stream_seq += 1;
                        let chunk = page.bytes[offset..offset + take].to_vec();
                        spec.replay
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(stream_seq, chunk.clone());
                        let _ = spec
                            .stream_tx
                            .send(TerminalStreamEvent::Data { stream_seq, chunk });
                        offset += take;
                    }
                    if page.exited {
                        exited_naturally = true;
                        break 'pump;
                    }
                }
                Err(_) => break 'pump,
            }
        }

        // Immediately release exited/ended remote shell & replay buffers (#1418, #1438).
        let removed = engine
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&spec.numeric_id);
        if let Some(entry) = removed {
            entry.close_and_release_buffers();
        } else {
            spec.replay
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear_and_shrink();
        }
        let released = if exited_naturally {
            engine
                .acp()
                .release_exited_terminal(&spec.scope, spec.handle)
                .unwrap_or(false)
        } else {
            false
        };
        if !released {
            let _ = engine
                .terminals()
                .terminate_session(&spec.scope, spec.handle);
        }
        let _ = spec.stream_tx.send(TerminalStreamEvent::Ended);
        engine.emit(HostEvent::TerminalEnded {
            handle: spec.numeric_id,
        });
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
