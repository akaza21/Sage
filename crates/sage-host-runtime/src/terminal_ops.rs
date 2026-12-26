//! Credit-bounded remote PTY lifecycle and streaming over `TerminalSessionPort`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{HostRpcError, TerminalOpRequest, TerminalOpResponse};
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_ROWS, TerminalAuthority, TerminalError, TerminalHandle,
    TerminalScope,
};
use tokio::sync::{Notify, broadcast};

use crate::engine_state_types::{
    INITIAL_CREDIT_BYTES, MAX_OPEN_REMOTE_PTYS, RemotePtyEntry, STREAM_CHANNEL_CAP,
    TerminalStreamEvent,
};
use crate::local_engine::LocalHostEngine;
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
                let (resp, _) = self
                    .open_remote_terminal_inner(project_id, cwd, cols, rows, initial_command, true)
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
            TerminalOpRequest::Close { handle } => {
                self.close_remote_terminal(handle).await?;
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
    ) -> Result<(TerminalOpResponse, broadcast::Receiver<TerminalStreamEvent>), HostRpcError> {
        let (resp, rx) = self
            .open_remote_terminal_inner(project_id, cwd, cols, rows, initial_command, false)
            .await?;
        let rx = rx.ok_or_else(|| HostRpcError::InvalidRequest {
            message: "missing initial terminal receiver".into(),
        })?;
        Ok((resp, rx))
    }

    async fn open_remote_terminal_inner(
        self: &Arc<Self>,
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
        keep_initial_rx_in_entry: bool,
    ) -> Result<
        (
            TerminalOpResponse,
            Option<broadcast::Receiver<TerminalStreamEvent>>,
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
            .create(authority.as_ref(), &scope, cols, rows, None, None)
            .await
            .map_err(map_terminal_error)?;
        let numeric_id = self
            .terminal_streams()
            .next_id
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        let (stream_tx, initial_rx) = broadcast::channel(STREAM_CHANNEL_CAP);
        let (stored_initial_rx, returned_rx) = if keep_initial_rx_in_entry {
            (Some(initial_rx), None)
        } else {
            (None, Some(initial_rx))
        };
        let credit = Arc::new(AtomicU64::new(INITIAL_CREDIT_BYTES));
        let credit_notify = Arc::new(Notify::new());
        let closed = Arc::new(AtomicBool::new(false));
        let resolved_cwd = cwd_override
            .or_else(|| {
                if pid_str == HOME_TERMINAL_PROJECT_ID {
                    Some(resolve_home_dir(self.profile_dir()))
                } else {
                    self.primary_workspace(&pid_str)
                        .ok()
                        .map(|w| w.root().to_path_buf())
                }
            })
            .and_then(|p| RemotePath::new(p.to_string_lossy().into_owned()).ok());

        self.terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                numeric_id,
                RemotePtyEntry {
                    scope: scope.clone(),
                    handle: created.handle,
                    authority: Arc::clone(&authority),
                    credit: Arc::clone(&credit),
                    credit_notify: Arc::clone(&credit_notify),
                    closed: Arc::clone(&closed),
                    stream_tx: stream_tx.clone(),
                    initial_rx: Mutex::new(stored_initial_rx),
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
                cwd: resolved_cwd,
            },
            returned_rx,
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

    async fn close_remote_terminal(&self, handle: u64) -> Result<(), HostRpcError> {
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
        if matches!(
            self.terminals()
                .close(entry.authority.as_ref(), &entry.scope, entry.handle)
                .await,
            Err(TerminalError::InvalidScope)
        ) {
            let _ = self
                .terminals()
                .terminate_session(&entry.scope, entry.handle);
        }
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
