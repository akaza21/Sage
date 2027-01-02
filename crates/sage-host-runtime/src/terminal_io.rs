//! Remote PTY ordered input batching (`#1417`), decoupled coalesced resize,
//! and `AcpService`-integrated terminal teardown/reaping (`#1418`, `#1438`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_core::sync::lock;
use sage_host_protocol::rpc::{HostRpcError, MAX_REMOTE_WRITE_BATCH_BYTES};
use sage_terminal::{
    MAX_COLUMNS, MAX_ROWS, TerminalAuthority, TerminalHandle, TerminalScope, split_input_chunks,
};

use crate::local_engine::LocalHostEngine;
use crate::pty_manager::RemotePtyEntry;
use crate::terminal_stream::map_terminal_error;

struct WriteLookup {
    scope: TerminalScope,
    term_handle: TerminalHandle,
    authority: Arc<dyn TerminalAuthority + Send + Sync>,
    write_lock: Arc<tokio::sync::Mutex<()>>,
    last_write_seq: Arc<AtomicU64>,
}

struct ResizeLookup {
    scope: TerminalScope,
    term_handle: TerminalHandle,
    authority: Arc<dyn TerminalAuthority + Send + Sync>,
    resize_lock: Arc<tokio::sync::Mutex<()>>,
    pending_resize: Arc<Mutex<Option<(u16, u16)>>>,
}

impl LocalHostEngine {
    pub fn reap_orphaned_terminals(&self, idle_grace: Duration) -> usize {
        let expired = self.terminal_streams().take_orphaned(idle_grace);
        let count = expired.len();
        for (_id, scope, handle) in expired {
            let _ = self.terminals().terminate_session(&scope, handle);
        }
        let _ = self.inner.acp.reap_exited_terminals();
        count
    }

    pub fn reap_exited_terminals(&self) -> usize {
        self.inner.acp.reap_exited_terminals()
    }

    pub fn release_chat_terminals(&self, project_id: &str, chat_id: &str) {
        if let (Ok(pid), Ok(cid)) = (SageProjectId::parse(project_id), SageChatId::parse(chat_id)) {
            let _ = self.inner.acp.release_chat_terminals(&pid, &cid);
        }
    }

    pub fn retain_terminal_projects(&self, live_projects: &HashSet<SageProjectId>) -> usize {
        self.close_remote_terminals(|entry| !live_projects.contains(&entry.scope.project));
        self.inner
            .acp
            .retain_terminal_projects(live_projects)
            .unwrap_or(0)
    }

    pub(crate) async fn write_remote_terminal(
        &self,
        handle: u64,
        data: Vec<u8>,
    ) -> Result<(), HostRpcError> {
        if data.is_empty() {
            return Ok(());
        }
        let target = self.lookup_write_terminal(handle)?;
        let _guard = target.write_lock.lock().await;
        for slice in split_input_chunks(&data, MAX_REMOTE_WRITE_BATCH_BYTES) {
            self.terminals()
                .write_input_batch(
                    target.authority.as_ref(),
                    &target.scope,
                    target.term_handle,
                    slice,
                )
                .await
                .map_err(map_terminal_error)?;
        }
        Ok(())
    }

    pub(crate) async fn write_remote_terminal_batch(
        &self,
        handle: u64,
        seq: u64,
        data: Vec<u8>,
    ) -> Result<(), HostRpcError> {
        if data.is_empty() || data.len() > MAX_REMOTE_WRITE_BATCH_BYTES {
            return Err(HostRpcError::InvalidRequest {
                message: format!(
                    "terminal write batch must be 1..={MAX_REMOTE_WRITE_BATCH_BYTES} bytes"
                ),
            });
        }
        let target = self.lookup_write_terminal(handle)?;
        let _guard = target.write_lock.lock().await;
        if seq > 0 && seq <= target.last_write_seq.load(Ordering::Acquire) {
            return Ok(());
        }
        self.terminals()
            .write_input_batch(
                target.authority.as_ref(),
                &target.scope,
                target.term_handle,
                &data,
            )
            .await
            .map_err(map_terminal_error)?;
        if seq > 0 {
            target.last_write_seq.store(seq, Ordering::Release);
        }
        Ok(())
    }

    /// Coalesced resize that NEVER waits on per-handle `write_lock` (`#1417`).
    pub(crate) async fn resize_remote_terminal(
        &self,
        handle: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), HostRpcError> {
        let target = self.lookup_resize_terminal(handle)?;
        let clamped = (cols.clamp(1, MAX_COLUMNS), rows.clamp(1, MAX_ROWS));
        *target
            .pending_resize
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(clamped);
        let _guard = target.resize_lock.lock().await;
        loop {
            let next = {
                target
                    .pending_resize
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
            };
            let Some((c, r)) = next else {
                break;
            };
            self.terminals()
                .resize(
                    target.authority.as_ref(),
                    &target.scope,
                    target.term_handle,
                    c,
                    r,
                )
                .await
                .map_err(map_terminal_error)?;
        }
        Ok(())
    }

    pub(crate) fn close_project_terminals(&self, project_id: &str) {
        self.close_remote_terminals(|entry| entry.scope.project.as_str() == project_id);
        if let Ok(pid) = SageProjectId::parse(project_id) {
            let _ = self.inner.acp.release_project_terminals(&pid);
        }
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

    pub(crate) fn close_remote_terminal(&self, handle: u64) -> Result<(), HostRpcError> {
        let entry = self
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&handle)
            .ok_or_else(|| HostRpcError::NotFound {
                message: format!("unknown terminal handle {handle}"),
            })?;
        entry.close_and_release_buffers();
        let _ = self
            .terminals()
            .terminate_session(&entry.scope, entry.handle);
        Ok(())
    }

    fn lookup_write_terminal(&self, handle: u64) -> Result<WriteLookup, HostRpcError> {
        let guard = self
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle).ok_or_else(|| HostRpcError::NotFound {
            message: format!("unknown terminal handle {handle}"),
        })?;
        Ok(WriteLookup {
            scope: entry.scope.clone(),
            term_handle: entry.handle,
            authority: Arc::clone(&entry.authority),
            write_lock: Arc::clone(&entry.write_lock),
            last_write_seq: Arc::clone(&entry.last_write_seq),
        })
    }

    fn lookup_resize_terminal(&self, handle: u64) -> Result<ResizeLookup, HostRpcError> {
        let guard = self
            .terminal_streams()
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle).ok_or_else(|| HostRpcError::NotFound {
            message: format!("unknown terminal handle {handle}"),
        })?;
        Ok(ResizeLookup {
            scope: entry.scope.clone(),
            term_handle: entry.handle,
            authority: Arc::clone(&entry.authority),
            resize_lock: Arc::clone(&entry.resize_lock),
            pending_resize: Arc::clone(&entry.pending_resize),
        })
    }
}
