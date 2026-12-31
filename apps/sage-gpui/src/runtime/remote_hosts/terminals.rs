//! Remote terminal open, batched write, coalesced resize, credit flow, and close helpers
//! (`#1417`, `#1418`, `#1438`).

use std::sync::Arc;

use sage_host_protocol::id::{HostId, HostInstanceId, RemotePath};
use sage_host_protocol::rpc::{HostRequest, HostResponse, TerminalOpRequest, TerminalOpResponse};
use sage_host_runtime::{HostBackend as _, TerminalStreamEvent};
use sage_remote_transport::session_terminals::{TerminalCreditBatcher, TerminalResizeSender};
use tokio::sync::broadcast;

use super::ops::AbortOnDrop;
use super::transport::{lock, map_rpc_err};
use crate::runtime::BackendRuntime;

fn close_terminal(handle: u64) -> HostRequest {
    HostRequest::TerminalOp(TerminalOpRequest::Close { handle })
}

impl BackendRuntime {
    pub async fn open_terminal_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
    ) -> Result<
        (
            u64,
            Option<RemotePath>,
            Option<broadcast::Receiver<TerminalStreamEvent>>,
        ),
        String,
    > {
        let resp = self
            .call_host(
                host_id,
                HostRequest::TerminalOp(TerminalOpRequest::Open {
                    project_id,
                    cwd,
                    cols,
                    rows,
                    initial_command,
                }),
            )
            .await
            .map_err(|e| e.to_string())?;
        let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, cwd }) = resp else {
            return Err("unexpected TerminalOp::Open response".into());
        };
        let stream = match host_id {
            HostId::Local => self.inner.backend.subscribe_terminal(handle),
            HostId::Remote(iid) => self
                .active_remote_by_instance(iid)
                .ok()
                .and_then(|e| e.session.subscribe_terminal(handle)),
        };
        Ok((handle, cwd, stream))
    }

    /// Sends ordered terminal input using negotiated `WriteBatch` (up to 64 KiB) or legacy
    /// 4 KiB fallback (`#1417`).
    pub async fn write_terminal_input_for_host(
        &self,
        host_id: HostId,
        handle: u64,
        data: &[u8],
    ) -> Result<usize, String> {
        match host_id {
            HostId::Local => {
                self.write_terminal_for_host(host_id, handle, data.to_vec())
                    .await?;
                Ok(1)
            }
            HostId::Remote(iid) => {
                let entry = self.active_remote_by_instance(iid)?;
                let client_id = self.inner.remote_hosts.client_id.clone();
                let owned = data.to_vec();
                let task = self.tokio_handle().spawn(async move {
                    entry
                        .session
                        .write_terminal_input(&client_id, handle, &owned)
                        .await
                });
                let _abort = AbortOnDrop(task.abort_handle());
                task.await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| map_rpc_err(e).public_message())
            }
        }
    }

    pub fn spawn_terminal_resize_coalescer(
        &self,
        iid: HostInstanceId,
        handle: u64,
    ) -> Result<TerminalResizeSender, String> {
        let entry = self.active_remote_by_instance(iid)?;
        let client_id = self.inner.remote_hosts.client_id.clone();
        Ok(entry
            .session
            .spawn_terminal_resize_coalescer(client_id, handle))
    }

    pub fn new_terminal_credit_batcher(
        &self,
        iid: HostInstanceId,
        handle: u64,
    ) -> Result<TerminalCreditBatcher, String> {
        let entry = self.active_remote_by_instance(iid)?;
        Ok(TerminalCreditBatcher::new(
            Arc::clone(&entry.session),
            handle,
        ))
    }

    pub async fn write_terminal_for_host(
        &self,
        host_id: HostId,
        handle: u64,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.call_host(
            host_id,
            HostRequest::TerminalOp(TerminalOpRequest::Write { handle, data }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    pub async fn resize_terminal_for_host(
        &self,
        host_id: HostId,
        handle: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        self.call_host(
            host_id,
            HostRequest::TerminalOp(TerminalOpRequest::Resize { handle, cols, rows }),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    pub fn add_terminal_credit_for_host(
        &self,
        host_id: HostId,
        handle: u64,
        add_bytes: u32,
    ) -> Result<(), String> {
        match host_id {
            HostId::Local => self
                .inner
                .backend
                .add_terminal_credit(handle, add_bytes)
                .map_err(|e| e.to_string()),
            HostId::Remote(iid) => self
                .active_remote_by_instance(iid)?
                .session
                .add_terminal_credit(handle, add_bytes)
                .map_err(|e| e.to_string()),
        }
    }

    pub async fn add_terminal_credit_reliable_for_host(
        &self,
        host_id: HostId,
        handle: u64,
        add_bytes: u32,
    ) -> Result<(), String> {
        match host_id {
            HostId::Local => self
                .inner
                .backend
                .add_terminal_credit(handle, add_bytes)
                .map_err(|e| e.to_string()),
            HostId::Remote(iid) => {
                let entry = self.active_remote_by_instance(iid)?;
                self.tokio_handle()
                    .spawn(async move {
                        entry
                            .session
                            .add_terminal_credit_reliable(handle, add_bytes)
                            .await
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            }
        }
    }

    pub async fn close_terminal_for_host(&self, host_id: HostId, handle: u64) {
        if let HostId::Remote(iid) = host_id {
            if let Ok(entry) = self.active_remote_by_instance(iid) {
                entry.session.forget_terminal(handle);
            }
            if let Some(kept) = lock(&self.inner.remote_hosts.open_terminals).get_mut(&iid) {
                kept.remove(&handle);
            }
            if self
                .call_host(host_id, close_terminal(handle))
                .await
                .is_err()
            {
                lock(&self.inner.remote_hosts.closed_while_away)
                    .entry(iid)
                    .or_default()
                    .push(handle);
            }
            return;
        }
        let _ = self.call_host(host_id, close_terminal(handle)).await;
    }

    pub fn close_terminals_closed_while_away(&self) {
        let closed = std::mem::take(&mut *lock(&self.inner.remote_hosts.closed_while_away));
        for (iid, handles) in closed {
            if !self.is_remote_host_connected(iid) {
                lock(&self.inner.remote_hosts.closed_while_away)
                    .entry(iid)
                    .or_default()
                    .extend(handles);
                continue;
            }
            let rt = self.clone();
            self.tokio_handle().spawn(async move {
                for handle in handles {
                    let _ = rt
                        .call_host(HostId::Remote(iid), close_terminal(handle))
                        .await;
                }
            });
        }
    }
}
