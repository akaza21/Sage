//! RPC dispatch, abort-on-drop cancellation (`#1407`), event bridging, SOCKS5 proxy,
//! and remote project root/download lookup.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_core::error::{AppError, AppResult};
use sage_core::perf_trace::ActionId;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId, RemotePath};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{
    ClassifiedWorkspacePath, HostRequest, HostResponse, HostRpcError, TerminalOpRequest,
    WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::session_mux::RemoteHostSession;
use sage_remote_transport::socks_proxy::LocalSocks5Proxy;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

use super::transport::{ActiveRemoteSession, NOT_CONNECTED, SshTunnelDialer, lock, map_rpc_err};
use crate::runtime::{BackendRuntime, RuntimeEvent};

pub(super) struct AbortOnDrop(pub(super) AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl BackendRuntime {
    pub(crate) fn active_remote_by_instance(
        &self,
        iid: HostInstanceId,
    ) -> Result<Arc<ActiveRemoteSession>, String> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&iid)
            .cloned()
            .ok_or_else(|| NOT_CONNECTED.to_owned())
    }

    pub(super) fn bridge_session_events(
        &self,
        iid: HostInstanceId,
        session: &Arc<RemoteHostSession>,
    ) -> AbortHandle {
        let mut events_rx = session.subscribe();
        let mut state_rx = session.watch_connection();
        let rt_events = self.inner.runtime_events.clone();
        let host_id = HostId::Remote(iid);
        let session_ref = Arc::clone(session);
        let by_instance = Arc::downgrade(&self.inner);
        self.tokio_handle()
            .spawn(async move {
                let mut was_connected =
                    matches!(*state_rx.borrow(), HostConnectionState::Connected { .. });
                loop {
                    tokio::select! {
                        ev = events_rx.recv() => match ev {
                            Ok(seq_ev) => {
                                let _ = rt_events.send(RuntimeEvent::Host(HostEventEnvelope {
                                    host_id,
                                    event: seq_ev.event,
                                }));
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                let _ = rt_events.send(RuntimeEvent::Host(HostEventEnvelope {
                                    host_id,
                                    event: HostEvent::Resync,
                                }));
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        },
                        changed = state_rx.changed() => {
                            if changed.is_err() {
                                break;
                            }
                            let now_connected = matches!(
                                *state_rx.borrow(),
                                HostConnectionState::Connected { .. }
                            );
                            if now_connected != was_connected {
                                was_connected = now_connected;
                                if now_connected
                                    && let Some(inner) = by_instance.upgrade()
                                    && let Some(entry) =
                                        lock(&inner.remote_hosts.by_instance).get(&iid).cloned()
                                {
                                    entry.dev_ports.clear();
                                }
                                let _ = rt_events.send(RuntimeEvent::ConnectionChanged);
                            }
                        }
                    }
                }
                let _ = session_ref;
            })
            .abort_handle()
    }

    /// Dispatches a `HostRequest` to `host_id` with abort-on-drop cancellation (`#1407`, `#1411`).
    pub(crate) async fn call_host(
        &self,
        host_id: HostId,
        req: HostRequest,
    ) -> AppResult<HostResponse> {
        self.call_host_with_action(host_id, req, None).await
    }

    /// Dispatches a `HostRequest` with optional `#1383` native action-trace correlation.
    pub(crate) async fn call_host_with_action(
        &self,
        host_id: HostId,
        req: HostRequest,
        action_id: Option<ActionId>,
    ) -> AppResult<HostResponse> {
        let client_id = self.inner.remote_hosts.client_id.clone();
        match host_id {
            HostId::Local => {
                if let Some(aid) = action_id
                    && sage_core::perf_trace::is_enabled()
                {
                    let (res, _spans) = self
                        .inner
                        .engine
                        .dispatch_traced(&client_id, req, Some(aid.0))
                        .await;
                    return res.map_err(map_rpc_err);
                }
                self.inner
                    .backend
                    .call(&client_id, req)
                    .await
                    .map_err(map_rpc_err)
            }
            HostId::Remote(iid) => {
                let entry = self
                    .active_remote_by_instance(iid)
                    .map_err(AppError::ComputerDidNotAnswer)?;
                let connect_started_at = entry.connect_started_at;
                let handle = self.tokio_handle().spawn(async move {
                    entry
                        .session
                        .call_with_action(&client_id, req, action_id)
                        .await
                });
                let _abort_on_drop = AbortOnDrop(handle.abort_handle());
                let resp = handle
                    .await
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))?
                    .map_err(map_rpc_err)?;
                if matches!(
                    resp,
                    HostResponse::ResyncSnapshot(_)
                        | HostResponse::Bootstrap(_)
                        | HostResponse::ThreadList(_)
                        | HostResponse::ChatPage(_)
                ) {
                    self.note_first_usable_thread_loaded(iid, connect_started_at);
                }
                Ok(resp)
            }
        }
    }

    fn note_first_usable_thread_loaded(&self, iid: HostInstanceId, started_at: Instant) {
        let key = iid.to_string();
        let mut timings = lock(&self.inner.remote_hosts.last_connect_timings);
        if let Some(entry) = timings.get_mut(&key)
            && entry.first_usable_thread_ms.is_none()
        {
            entry.first_usable_thread_ms =
                Some(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
    }

    pub(crate) async fn resize_remote_terminal_rpc(
        &self,
        iid: HostInstanceId,
        handle: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), HostRpcError> {
        let entry = self
            .active_remote_by_instance(iid)
            .map_err(|message| HostRpcError::Disconnected { message })?;
        let client_id = self.inner.remote_hosts.client_id.clone();
        let req = HostRequest::TerminalOp(TerminalOpRequest::Resize { handle, cols, rows });
        entry.session.call(&client_id, req).await.map(|_| ())
    }

    pub(crate) async fn wait_remote_host_connected(&self, iid: HostInstanceId) -> bool {
        let mut events = self.subscribe_runtime_events();
        if self.is_remote_host_connected(iid) {
            tokio::time::sleep(Duration::from_millis(25)).await;
            return true;
        }
        loop {
            let session_notify = self.inner.remote_hosts.session_changed.notified();
            tokio::pin!(session_notify);
            session_notify.as_mut().enable();
            if self.is_remote_host_connected(iid) {
                return true;
            }
            tokio::select! {
                () = &mut session_notify => {}
                ev = events.recv() => match ev {
                    Ok(RuntimeEvent::ConnectionChanged)
                    | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return false,
                }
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

    pub fn remote_client_id(&self) -> &str {
        &self.inner.remote_hosts.client_id
    }

    pub fn current_socks_proxy_port(&self, host_id: HostInstanceId) -> Option<u16> {
        let entry = self.active_remote_by_instance(host_id).ok()?;
        let guard = entry.socks_proxy.try_lock().ok()?;
        guard.as_ref().map(|p| p.addr().port())
    }

    /// Idempotently returns or binds the single per-session SOCKS5 proxy for `host_id` (`#1440`).
    pub(crate) async fn open_socks_proxy_for_host(
        &self,
        host_id: HostInstanceId,
    ) -> Result<u16, String> {
        let entry = self.active_remote_by_instance(host_id)?;
        if let Ok(guard) = entry.socks_proxy.try_lock()
            && let Some(proxy) = guard.as_ref()
        {
            return Ok(proxy.addr().port());
        }
        let client_id = self.inner.remote_hosts.client_id.clone();
        self.tokio_handle()
            .spawn(async move {
                let mut guard = entry.socks_proxy.lock().await;
                if let Some(proxy) = guard.as_ref() {
                    return Ok(proxy.addr().port());
                }
                let dialer = Arc::new(SshTunnelDialer {
                    client_id,
                    session: Arc::clone(&entry.session),
                });
                let proxy = LocalSocks5Proxy::bind(dialer)
                    .await
                    .map_err(|e| e.to_string())?;
                let port = proxy.addr().port();
                *guard = Some(Arc::new(proxy));
                Ok(port)
            })
            .await
            .map_err(|e| e.to_string())?
    }
}
