//! `HostId`-scoped workspace, dev-port, SOCKS5, and terminal operations on `BackendRuntime`.

use std::mem::discriminant;
use std::sync::Arc;

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope, ListeningPort};
use sage_host_protocol::id::{HostId, HostInstanceId, RemotePath};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{
    ClassifiedWorkspacePath, HostRequest, HostResponse, TerminalOpRequest, TerminalOpResponse,
    WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::backend::{HostBackend, TerminalStreamEvent};
use sage_remote_transport::session_mux::RemoteHostSession;
use sage_remote_transport::socks_proxy::LocalSocks5Proxy;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::task::AbortHandle;

use super::transport::{ActiveRemoteSession, NOT_CONNECTED, SshTunnelDialer, lock, map_rpc_err};
use crate::runtime::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    pub(crate) fn active_remote_by_instance(
        &self,
        host_id: HostInstanceId,
    ) -> Result<Arc<ActiveRemoteSession>, String> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .cloned()
            .ok_or_else(|| NOT_CONNECTED.to_owned())
    }

    pub(super) fn bridge_session_events(
        &self,
        iid: HostInstanceId,
        session: &RemoteHostSession,
    ) -> AbortHandle {
        let mut events = session.subscribe();
        let mut connection = session.watch_connection();
        let tx = self.inner.runtime_events.clone();
        let look = |state: &HostConnectionState| {
            let route = state.active_route().cloned();
            let pause = match state {
                HostConnectionState::Reconnecting { next_retry_ms, .. } => Some(*next_retry_ms),
                _ => None,
            };
            (discriminant(state), pause, route)
        };
        let mut shown = look(&connection.borrow_and_update());
        let bridge = async move {
            loop {
                let event = tokio::select! {
                    event = events.recv() => match event {
                        Ok(sequenced) => sequenced.event,
                        Err(RecvError::Lagged(_)) => HostEvent::Resync,
                        Err(RecvError::Closed) => break,
                    },
                    Ok(()) = connection.changed() => {
                        let state = look(&connection.borrow_and_update());
                        if shown == state {
                            continue;
                        }
                        let event = if shown.0 == state.0 {
                            RuntimeEvent::ConnectingStep
                        } else {
                            RuntimeEvent::ConnectionChanged
                        };
                        shown = state;
                        let _ = tx.send(event);
                        continue;
                    }
                };
                let host_id = HostId::Remote(iid);
                let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope { host_id, event }));
            }
        };
        self.tokio_handle().spawn(bridge).abort_handle()
    }

    pub(crate) async fn call_host(
        &self,
        host_id: HostId,
        req: HostRequest,
    ) -> AppResult<HostResponse> {
        let client_id = self.inner.remote_hosts.client_id.clone();
        match host_id {
            HostId::Local => self
                .inner
                .backend
                .call(&client_id, req)
                .await
                .map_err(map_rpc_err),
            HostId::Remote(iid) => {
                let entry = self
                    .active_remote_by_instance(iid)
                    .map_err(AppError::ComputerDidNotAnswer)?;
                self.tokio_handle()
                    .spawn(async move { entry.session.call(&client_id, req).await })
                    .await
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))?
                    .map_err(map_rpc_err)
            }
        }
    }

    pub async fn classify_workspace_paths_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        paths: Vec<String>,
    ) -> AppResult<Vec<ClassifiedWorkspacePath>> {
        let req = HostRequest::WorkspaceOp(WorkspaceOpRequest::ClassifyWorkspacePaths {
            project_id: project_id.to_owned(),
            paths,
        });
        match self.call_host(host_id, req).await? {
            HostResponse::WorkspaceOp(WorkspaceOpResponse::ClassifiedPaths { results }) => {
                Ok(results)
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected classify response".into(),
            )),
        }
    }

    pub fn cached_remote_root_path(
        &self,
        host_id: HostInstanceId,
        project_id: &str,
        root_id: &str,
    ) -> Option<RemotePath> {
        lock(&self.inner.remote_hosts.root_paths_cache)
            .get(&(host_id, project_id.to_owned()))
            .and_then(|roots| {
                roots
                    .iter()
                    .find(|(id, _)| id == root_id)
                    .map(|(_, path)| path.clone())
            })
    }

    pub fn cached_remote_project_roots(
        &self,
        host_id: HostInstanceId,
        project_id: &str,
    ) -> Option<Vec<(String, RemotePath)>> {
        lock(&self.inner.remote_hosts.root_paths_cache)
            .get(&(host_id, project_id.to_owned()))
            .cloned()
    }

    pub async fn fetch_project_root_paths_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> AppResult<Vec<(String, RemotePath)>> {
        if let HostId::Remote(iid) = host_id
            && let Some(cached) = self.cached_remote_project_roots(iid, project_id)
        {
            return Ok(cached);
        }
        let req = HostRequest::WorkspaceOp(WorkspaceOpRequest::ProjectRootPaths {
            project_id: project_id.to_owned(),
        });
        let roots = match self.call_host(host_id, req).await? {
            HostResponse::WorkspaceOp(WorkspaceOpResponse::RootPaths { roots }) => roots
                .into_iter()
                .map(|r| (r.root_id, r.path))
                .collect::<Vec<_>>(),
            _ => {
                return Err(AppError::InvalidRequest(
                    "unexpected ProjectRootPaths response".into(),
                ));
            }
        };
        if let HostId::Remote(iid) = host_id {
            let mut cache = lock(&self.inner.remote_hosts.root_paths_cache);
            if cache.len() >= 64 {
                cache.clear();
            }
            cache.insert((iid, project_id.to_owned()), roots.clone());
        }
        Ok(roots)
    }

    pub async fn read_workspace_file_for_download(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: ResourceRef,
    ) -> AppResult<Vec<u8>> {
        let text_req = HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadText {
            project_id: project_id.to_owned(),
            resource: resource.clone(),
        });
        if let Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::ReadText(file))) =
            self.call_host(host_id, text_req).await
        {
            return Ok(file.content.into_bytes());
        }
        let img_req = HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadImage {
            project_id: project_id.to_owned(),
            resource,
        });
        match self.call_host(host_id, img_req).await? {
            HostResponse::WorkspaceOp(WorkspaceOpResponse::ReadImage { bytes }) => Ok(bytes),
            _ => Err(AppError::InvalidRequest(
                "failed to read remote file".into(),
            )),
        }
    }

    pub async fn list_dev_ports_for_host(&self, host_id: HostId) -> AppResult<Vec<ListeningPort>> {
        match self.call_host(host_id, HostRequest::ListDevPorts).await? {
            HostResponse::DevPorts(ports) => Ok(ports),
            _ => Err(AppError::InvalidRequest(
                "unexpected dev ports response".into(),
            )),
        }
    }

    pub fn remote_client_id(&self) -> &str {
        &self.inner.remote_hosts.client_id
    }

    pub fn current_socks_proxy_port(&self, host_id: HostInstanceId) -> Option<u16> {
        let entry = self.active_remote_by_instance(host_id).ok()?;
        let guard = entry.socks_proxy.try_lock().ok()?;
        guard.as_ref().map(|p| p.addr().port())
    }

    pub(crate) async fn open_socks_proxy_for_host(
        &self,
        host_id: HostInstanceId,
    ) -> Result<u16, String> {
        let entry = self.active_remote_by_instance(host_id)?;
        let mut guard = entry.socks_proxy.lock().await;
        if let Some(proxy) = guard.as_ref() {
            return Ok(proxy.addr().port());
        }
        let dialer = Arc::new(SshTunnelDialer {
            client_id: self.inner.remote_hosts.client_id.clone(),
            session: Arc::clone(&entry.session),
        });
        let proxy = self
            .tokio_handle()
            .spawn(async move { LocalSocks5Proxy::bind(dialer).await })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let port = proxy.addr().port();
        *guard = Some(Arc::new(proxy));
        Ok(port)
    }

    pub async fn open_terminal_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
    ) -> sage_core::error::AppResult<(
        u64,
        Option<RemotePath>,
        Option<broadcast::Receiver<TerminalStreamEvent>>,
    )> {
        let req = HostRequest::TerminalOp(TerminalOpRequest::Open {
            project_id,
            cwd,
            cols,
            rows,
            initial_command,
        });
        match self
            .call_host(host_id, req)
            .await
            .map_err(|e| sage_core::error::AppError::ComputerDidNotAnswer(e.to_string()))?
        {
            HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, cwd }) => {
                let stream = match host_id {
                    HostId::Local => {
                        HostBackend::subscribe_terminal(self.inner.backend.as_ref(), handle)
                    }
                    HostId::Remote(iid) => self
                        .active_remote_by_instance(iid)
                        .ok()
                        .and_then(|e| e.session.subscribe_terminal(handle)),
                };
                Ok((handle, cwd, stream))
            }
            _ => Err(sage_core::error::AppError::InvalidRequest(
                "unexpected terminal open response".into(),
            )),
        }
    }

    pub(crate) async fn write_terminal_for_host(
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

    pub(crate) async fn resize_terminal_for_host(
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

    pub async fn close_terminal_for_host(&self, host_id: HostId, handle: u64) {
        if let HostId::Remote(iid) = host_id {
            if let Some(kept) = lock(&self.inner.remote_hosts.open_terminals).get_mut(&iid) {
                kept.remove(&handle);
            }
            if let Ok(entry) = self.active_remote_by_instance(iid) {
                entry.session.forget_terminal(handle);
            }
        }
        let close = HostRequest::TerminalOp(TerminalOpRequest::Close { handle });
        if self.call_host(host_id, close).await.is_err()
            && let HostId::Remote(iid) = host_id
            && !self.is_remote_host_connected(iid)
        {
            let mut closed = lock(&self.inner.remote_hosts.closed_while_away);
            closed.entry(iid).or_default().push(handle);
        }
    }

    pub(crate) fn close_terminals_closed_while_away(&self) {
        let closed: Vec<_> = lock(&self.inner.remote_hosts.closed_while_away)
            .extract_if(|iid, _| self.is_remote_host_connected(*iid))
            .collect();
        for (iid, handle) in closed
            .into_iter()
            .flat_map(|(iid, handles)| handles.into_iter().map(move |handle| (iid, handle)))
        {
            let runtime = self.clone();
            self.tokio_handle().spawn(async move {
                runtime
                    .close_terminal_for_host(HostId::Remote(iid), handle)
                    .await;
            });
        }
    }

    pub(crate) fn add_terminal_credit_for_host(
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
}
