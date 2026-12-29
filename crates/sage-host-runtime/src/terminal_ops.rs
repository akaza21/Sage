//! Credit-bounded remote PTY lifecycle and streaming over `TerminalSessionPort`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_core::sync::lock;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{HostRpcError, TerminalOpRequest, TerminalOpResponse};
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_ROWS, TerminalAuthority, TerminalHandle, TerminalScope,
};
use tokio::sync::{Notify, broadcast};

use crate::engine_state_types::{
    INITIAL_CREDIT_BYTES, MAX_OPEN_REMOTE_PTYS, STREAM_CHANNEL_CAP, TerminalStreamEvent,
};
use crate::local_engine::LocalHostEngine;
use crate::pty_manager::{PtyAttachmentGuard, PtyReplayRing, RemotePtyEntry};
use crate::terminal_stream::{
    HOME_TERMINAL_PROJECT_ID, HostTerminalAuthority, map_terminal_error, resolve_home_dir,
    spawn_pty_pump, validate_terminal_cwd,
};

impl LocalHostEngine {
    pub(crate) async fn handle_terminal_op(
        self: &Arc<Self>,
        req: TerminalOpRequest,
    ) -> Result<TerminalOpResponse, HostRpcError> {
        match req {
            TerminalOpRequest::Open {
                project_id,
                cwd,
                cols,
                rows,
                initial_command,
            } => {
                let (resp, _, _) = self
                    .open_remote_terminal_inner(
                        project_id,
                        cwd,
                        cols,
                        rows,
                        initial_command,
                        None,
                        true,
                    )
                    .await?;
                Ok(resp)
            }
            TerminalOpRequest::Write { handle, data } => {
                self.write_remote_terminal(handle, data).await?;
                Ok(TerminalOpResponse::Ack)
            }
            TerminalOpRequest::Resize { handle, cols, rows } => {
                self.resize_remote_terminal(handle, cols, rows).await?;
                Ok(TerminalOpResponse::Ack)
            }
            TerminalOpRequest::Attach {
                handle,
                last_stream_seq,
            } => {
                let attached = self.terminal_streams().attach(handle, last_stream_seq)?;
                Ok(TerminalOpResponse::Attached {
                    latest_stream_seq: attached.latest_seq,
                    gap: attached.gap,
                })
            }
            TerminalOpRequest::Close { handle } => {
                self.close_remote_terminal(handle)?;
                Ok(TerminalOpResponse::Ack)
            }
        }
    }

    pub async fn open_remote_terminal_with_rx(
        self: &Arc<Self>,
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
        device: Option<String>,
    ) -> Result<
        (
            TerminalOpResponse,
            broadcast::Receiver<TerminalStreamEvent>,
            PtyAttachmentGuard,
        ),
        HostRpcError,
    > {
        let (resp, rx, guard) = self
            .open_remote_terminal_inner(project_id, cwd, cols, rows, initial_command, device, false)
            .await?;
        let rx = rx.ok_or_else(|| HostRpcError::InvalidRequest {
            message: "missing initial terminal receiver".into(),
        })?;
        let guard = guard.ok_or_else(|| HostRpcError::InvalidRequest {
            message: "missing initial terminal attachment guard".into(),
        })?;
        Ok((resp, rx, guard))
    }

    #[expect(clippy::type_complexity, reason = "daemon PTY attach bundle")]
    pub fn attach_remote_terminal_with_rx(
        &self,
        handle: u64,
        last_stream_seq: u64,
    ) -> Result<
        (
            TerminalOpResponse,
            Vec<(u64, Vec<u8>)>,
            bool,
            broadcast::Receiver<TerminalStreamEvent>,
            PtyAttachmentGuard,
        ),
        HostRpcError,
    > {
        let attached = self.terminal_streams().attach(handle, last_stream_seq)?;
        Ok((
            TerminalOpResponse::Attached {
                latest_stream_seq: attached.latest_seq,
                gap: attached.gap,
            },
            attached.missed,
            attached.gap,
            attached.rx,
            attached.guard,
        ))
    }

    pub fn snapshot_remote_terminal_tail(&self, handle: u64) -> Option<(u64, Vec<u8>)> {
        self.terminal_streams().snapshot_tail(handle)
    }

    pub fn reap_orphaned_terminals(&self, idle_grace: Duration) -> usize {
        let expired = self.terminal_streams().take_orphaned(idle_grace);
        let count = expired.len();
        for (_id, scope, handle) in expired {
            let _ = self.terminals().terminate_session(&scope, handle);
        }
        count
    }

    #[expect(clippy::too_many_arguments, reason = "internal PTY open wiring")]
    async fn open_remote_terminal_inner(
        self: &Arc<Self>,
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
        device: Option<String>,
        keep_initial_rx_in_entry: bool,
    ) -> Result<
        (
            TerminalOpResponse,
            Option<broadcast::Receiver<TerminalStreamEvent>>,
            Option<PtyAttachmentGuard>,
        ),
        HostRpcError,
    > {
        if self.terminal_streams().active_count() as usize >= MAX_OPEN_REMOTE_PTYS {
            return Err(HostRpcError::CapacityExceeded {
                message: "maximum open remote terminal sessions reached".into(),
            });
        }
        let pid_str = if project_id.trim().is_empty() {
            HOME_TERMINAL_PROJECT_ID.to_owned()
        } else {
            project_id
        };
        let pid = SageProjectId::parse(&pid_str).map_err(|e| HostRpcError::InvalidRequest {
            message: e.to_string(),
        })?;
        let generation = ProjectGeneration::new(1).map_err(|e| HostRpcError::InvalidRequest {
            message: e.to_string(),
        })?;
        let scope = TerminalScope {
            project: pid,
            chat: None,
            generation,
        };
        let cwd_override = cwd
            .as_ref()
            .and_then(|p| validate_terminal_cwd(self, &pid_str, p));
        let authority: Arc<dyn TerminalAuthority + Send + Sync> = Arc::new(HostTerminalAuthority {
            engine: Arc::clone(self),
            cwd_override: cwd_override.clone(),
        });
        let cols = cols.clamp(1, MAX_COLUMNS);
        let rows = rows.clamp(1, MAX_ROWS);
        let created = self
            .terminals()
            .create(authority.as_ref(), &scope, cols, rows, None)
            .await
            .map_err(map_terminal_error)?;
        let numeric_id = self.terminal_streams().mint_handle();
        let (stream_tx, initial_rx) = broadcast::channel(STREAM_CHANNEL_CAP);
        let replay = Arc::new(Mutex::new(PtyReplayRing::default()));
        let attached_clients = Arc::new(AtomicUsize::new(0));
        let detached_since = Arc::new(Mutex::new(Some(Instant::now())));
        let (stored_initial_rx, returned_rx, attach_guard) = if keep_initial_rx_in_entry {
            (Some(initial_rx), None, None)
        } else {
            let guard = PtyAttachmentGuard::acquire(
                Arc::clone(&attached_clients),
                Arc::clone(&detached_since),
            );
            (None, Some(initial_rx), Some(guard))
        };
        let credit = Arc::new(AtomicU64::new(INITIAL_CREDIT_BYTES));
        let credit_notify = Arc::new(Notify::new());
        let closed = Arc::new(AtomicBool::new(false));
        let resolved_cwd = cwd_override.or_else(|| {
            if pid_str == HOME_TERMINAL_PROJECT_ID {
                Some(resolve_home_dir(self.profile_dir()))
            } else {
                self.primary_workspace(&pid_str)
                    .ok()
                    .map(|w| w.root().to_path_buf())
            }
        });

        self.terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                numeric_id,
                RemotePtyEntry {
                    device,
                    scope: scope.clone(),
                    handle: created.handle,
                    folder: resolved_cwd.clone(),
                    authority: Arc::clone(&authority),
                    credit: Arc::clone(&credit),
                    credit_notify: Arc::clone(&credit_notify),
                    closed: Arc::clone(&closed),
                    stream_tx: stream_tx.clone(),
                    initial_rx: Mutex::new(stored_initial_rx),
                    replay: Arc::clone(&replay),
                    attached_clients,
                    detached_since,
                },
            );

        spawn_pty_pump(
            Arc::clone(self),
            numeric_id,
            scope,
            created.handle,
            authority,
            credit,
            credit_notify,
            closed,
            stream_tx,
            replay,
        );
        if let Some(cmd) = initial_command.filter(|c| !c.is_empty()) {
            let mut line = cmd.into_bytes();
            if !line.ends_with(b"\n") {
                line.push(b'\n');
            }
            let _ = self.write_remote_terminal(numeric_id, line).await;
        }
        Ok((
            TerminalOpResponse::Opened {
                handle: numeric_id,
                cwd: resolved_cwd.and_then(|path| {
                    let path = sage_core::win32_path::simplified(&path);
                    RemotePath::new(path.to_string_lossy()).ok()
                }),
            },
            returned_rx,
            attach_guard,
        ))
    }

    async fn write_remote_terminal(&self, handle: u64, data: Vec<u8>) -> Result<(), HostRpcError> {
        let (scope, term_handle, authority) = self.lookup_remote_terminal(handle)?;
        let text = String::from_utf8_lossy(&data).into_owned();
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
            self.terminals()
                .write_input(authority.as_ref(), &scope, term_handle, chunk)
                .await
                .map_err(map_terminal_error)?;
        }
        Ok(())
    }

    async fn resize_remote_terminal(
        &self,
        handle: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), HostRpcError> {
        let (scope, term_handle, authority) = self.lookup_remote_terminal(handle)?;
        self.terminals()
            .resize(
                authority.as_ref(),
                &scope,
                term_handle,
                cols.clamp(1, MAX_COLUMNS),
                rows.clamp(1, MAX_ROWS),
            )
            .await
            .map_err(map_terminal_error)
    }

    pub(crate) fn close_project_terminals(&self, project_id: &str) {
        self.close_remote_terminals(|entry| entry.scope.project.as_str() == project_id);
    }

    pub fn devices_with_terminals(&self) -> HashSet<String> {
        let sessions = lock(&self.terminal_streams().sessions);
        let devices = sessions.values().filter_map(|entry| entry.device.clone());
        devices.collect()
    }

    pub fn close_terminals_of_device(&self, device: &str) {
        self.close_remote_terminals(|entry| entry.device.as_deref() == Some(device));
    }

    pub fn close_all_remote_terminals(&self) {
        self.close_remote_terminals(|_| true);
    }

    fn close_remote_terminals(&self, is_ending: impl Fn(&RemotePtyEntry) -> bool) {
        let sessions = &self.terminal_streams().sessions;
        let ending: Vec<u64> = sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, entry)| is_ending(entry))
            .map(|(handle, _)| *handle)
            .collect();
        for handle in ending {
            let _ = self.close_remote_terminal(handle);
        }
    }

    fn close_remote_terminal(&self, handle: u64) -> Result<(), HostRpcError> {
        let entry = self
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&handle)
            .ok_or_else(|| HostRpcError::NotFound {
                message: format!("unknown terminal handle {handle}"),
            })?;
        entry.closed.store(true, Ordering::Release);
        entry.credit_notify.notify_waiters();
        let _ = self
            .terminals()
            .terminate_session(&entry.scope, entry.handle);
        Ok(())
    }

    fn lookup_remote_terminal(
        &self,
        handle: u64,
    ) -> Result<
        (
            TerminalScope,
            TerminalHandle,
            Arc<dyn TerminalAuthority + Send + Sync>,
        ),
        HostRpcError,
    > {
        let guard = self
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle).ok_or_else(|| HostRpcError::NotFound {
            message: format!("unknown terminal handle {handle}"),
        })?;
        Ok((
            entry.scope.clone(),
            entry.handle,
            Arc::clone(&entry.authority),
        ))
    }
}
