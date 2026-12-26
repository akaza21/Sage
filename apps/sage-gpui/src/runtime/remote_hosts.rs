//! Remote host management, discovery, connection lifecycle, and daemon control on `BackendRuntime`.

mod ops;
pub(super) mod transport;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostStatusResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::host_manager::{HandshakeHostInfo, HostManager};
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::ssh_config::{DiscoveredSshHost, parse_default_ssh_config};
use sage_remote_transport::ssh_transport::SshControlMaster;
use sage_remote_transport::tailscale_discovery::{TailscaleStatus, probe_tailscale_peers};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TlsClientOptions, cred_store_dir, pair_with_host,
};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute,
    RemoteHostsPreferences,
};
use uuid::Uuid;

use self::transport::{ActiveRemoteSession, RemoteConnector, lock};
pub use self::transport::{HostTestOutcome, to_store_arch, to_store_os, to_wire_route};
pub(super) use self::transport::{RemoteHostClientState, hydrate_host_manager};
use super::{BackendRuntime, RuntimeEvent};
use tokio::sync::broadcast::error::RecvError;

impl BackendRuntime {
    pub fn host_manager(&self) -> &Arc<HostManager> {
        &self.inner.host_manager
    }

    pub fn list_remote_hosts(&self) -> AppResult<Vec<RemoteHostRecord>> {
        self.settings().list_remote_hosts()
    }

    pub fn remote_hosts_preferences(&self) -> AppResult<RemoteHostsPreferences> {
        self.settings().remote_hosts_preferences()
    }

    pub fn set_remote_hosts_preferences(
        &self,
        prefs: RemoteHostsPreferences,
    ) -> AppResult<RemoteHostsPreferences> {
        self.settings().set_remote_hosts_preferences(prefs)
    }

    pub fn discover_ssh_config_hosts(&self) -> Result<Vec<DiscoveredSshHost>, String> {
        parse_default_ssh_config().map_err(|e| e.to_string())
    }

    pub async fn probe_tailscale_peers(&self) -> Result<TailscaleStatus, String> {
        self.run_tokio(probe_tailscale_peers()).await
    }

    async fn run_tokio<F, T, E>(&self, fut: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + 'static,
        E: std::fmt::Display + Send + 'static,
    {
        self.tokio_handle()
            .spawn(fut)
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }

    async fn open_session(
        &self,
        rec: &RemoteHostRecord,
        client_id: String,
        ssh_master: Arc<Mutex<Option<Arc<SshControlMaster>>>>,
    ) -> Result<(Arc<RemoteHostSession>, RouteKind), HostConnectError> {
        let routes = rec
            .routes
            .iter()
            .map(to_wire_route)
            .collect::<Result<Vec<_>, _>>()
            .map_err(HostConnectError::Transport)?;
        let first = routes
            .first()
            .cloned()
            .ok_or_else(|| HostConnectError::Transport("remote host has no routes".into()))?;
        let expected_host_id = HostInstanceId::parse(&rec.host_id).ok();
        let conn = Arc::new(RemoteConnector {
            routes,
            expected: expected_host_id,
            timeout: rec.connect_timeout_secs,
            profile: self.profile_dir().to_path_buf(),
            ssh_master,
        });
        let cfg = SessionConfig {
            client_id,
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            expected_host_id,
            auth_proof: None,
            ping_cohort: None,
        };
        let session = self
            .tokio_handle()
            .spawn(async move { RemoteHostSession::connect_once(conn, cfg).await })
            .await
            .map_err(|e| HostConnectError::Transport(e.to_string()))?
            .map_err(HostConnectError::from)?;
        Ok((session, first))
    }

    pub fn upsert_remote_host(&self, record: RemoteHostRecord) -> AppResult<RemoteHostRecord> {
        let saved = self.settings().upsert_remote_host(record)?;
        if let Ok(iid) = HostInstanceId::parse(&saved.host_id) {
            for r in &saved.routes {
                if let Ok(wr) = to_wire_route(r) {
                    let _ =
                        self.inner
                            .host_manager
                            .register_host_route(iid, &saved.display_name, wr);
                }
            }
        }
        Ok(saved)
    }

    pub fn delete_remote_host(&self, host_id: &str) -> AppResult<()> {
        let _ = self.disconnect_remote_host(host_id);
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            let _ = CredentialStore::in_dir(cred_store_dir(self.profile_dir())).delete(iid);
        }
        self.settings().delete_remote_host(host_id)
    }

    pub fn host_connection_states(&self) -> HashMap<String, HostConnectionState> {
        let mut out = lock(&self.inner.remote_hosts.transient).clone();
        for (k, v) in lock(&self.inner.remote_hosts.sessions).iter() {
            out.insert(k.clone(), v.session.connection_state());
        }
        out
    }

    pub fn host_connection_state(&self, host_id: &str) -> HostConnectionState {
        if let Some(entry) = lock(&self.inner.remote_hosts.sessions)
            .get(host_id)
            .cloned()
        {
            return entry.session.connection_state();
        }
        lock(&self.inner.remote_hosts.transient)
            .get(host_id)
            .cloned()
            .unwrap_or(HostConnectionState::Disconnected)
    }

    pub async fn connect_remote_host(&self, host_id: &str) -> Result<RemoteHostRecord, String> {
        let rec = self
            .settings()
            .get_remote_host(host_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "remote host not found".to_owned())?;
        let first = rec
            .routes
            .first()
            .and_then(|r| to_wire_route(r).ok())
            .ok_or_else(|| "remote host has no routes".to_owned())?;
        lock(&self.inner.remote_hosts.transient).insert(
            rec.host_id.clone(),
            HostConnectionState::Connecting {
                route: first,
                attempt: 1,
            },
        );
        let ssh_master = Arc::new(Mutex::new(None));
        let session = match self
            .open_session(
                &rec,
                self.inner.remote_hosts.client_id.clone(),
                Arc::clone(&ssh_master),
            )
            .await
        {
            Ok((s, _)) => s,
            Err(cerr) => {
                lock(&self.inner.remote_hosts.transient).insert(
                    rec.host_id.clone(),
                    HostConnectionState::Failed {
                        error: cerr.clone(),
                    },
                );
                return Err(cerr.to_string());
            }
        };
        let iid = session.host_instance_id();
        let promoted = self
            .settings()
            .promote_host_instance_id(&rec.host_id, &iid.to_string(), Vec::new())
            .unwrap_or_else(|_| rec.clone());
        if let Ok(HostResponse::HostStatus(st)) = session
            .call(&self.inner.remote_hosts.client_id, HostRequest::HostStatus)
            .await
        {
            let _ = self.settings().update_remote_host_runtime_cache(
                &promoted.host_id,
                now_millis(),
                RemoteHostOsKind::parse(st.os.as_str()),
                RemoteHostArch::parse(st.arch.as_str()),
                None,
            );
            if let HostConnectionState::Connected { active_route, .. } = session.connection_state()
            {
                let _ = self
                    .inner
                    .host_manager
                    .merge_on_handshake(HandshakeHostInfo {
                        pending_key: None,
                        expected_host_id: Some(iid),
                        ack_host_id: iid,
                        display_name: promoted.display_name.clone(),
                        active_route,
                        os: st.os,
                        arch: st.arch,
                        always_on: promoted.always_on,
                    });
            }
        }
        let mut rx = session.subscribe();
        let tx = self.inner.runtime_events.clone();
        let event_bridge = self
            .tokio_handle()
            .spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(seq_ev) => {
                            let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Remote(iid),
                                event: seq_ev.event,
                            }));
                        }
                        Err(RecvError::Lagged(_)) => {
                            let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Remote(iid),
                                event: HostEvent::Resync,
                            }));
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            })
            .abort_handle();
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            session,
            ssh_master,
            socks_proxy: tokio::sync::Mutex::new(None),
            event_bridge: Mutex::new(Some(event_bridge)),
        });
        if let Some(old) = lock(&self.inner.remote_hosts.sessions).remove(&rec.host_id) {
            old.session.shutdown();
        }
        if let Some(old) = lock(&self.inner.remote_hosts.sessions)
            .insert(promoted.host_id.clone(), Arc::clone(&entry))
        {
            old.session.shutdown();
        }
        lock(&self.inner.remote_hosts.by_instance).insert(iid, entry);
        lock(&self.inner.remote_hosts.transient).remove(&rec.host_id);
        self.settings()
            .get_remote_host(&promoted.host_id)
            .map(|o| o.unwrap_or(promoted))
            .map_err(|e| e.to_string())
    }

    pub fn disconnect_remote_host(&self, host_id: &str) -> Result<(), String> {
        if let Some(entry) = lock(&self.inner.remote_hosts.sessions).remove(host_id) {
            lock(&self.inner.remote_hosts.by_instance).remove(&entry.instance_id);
            if let Some(abort) = lock(&entry.event_bridge).take() {
                abort.abort();
            }
            entry.session.shutdown();
        }
        lock(&self.inner.remote_hosts.transient).remove(host_id);
        Ok(())
    }

    pub fn is_remote_host_connected(&self, host_id: HostInstanceId) -> bool {
        lock(&self.inner.remote_hosts.by_instance).contains_key(&host_id)
    }

    pub async fn test_remote_host(
        &self,
        record: RemoteHostRecord,
    ) -> Result<HostTestOutcome, String> {
        let start = Instant::now();
        let (session, _) = self
            .open_session(
                &record,
                format!("test-{}", Uuid::new_v4()),
                Arc::new(Mutex::new(None)),
            )
            .await
            .map_err(|e| e.to_string())?;
        let resp = session
            .call("test-probe", HostRequest::HostStatus)
            .await
            .map_err(|e| e.to_string());
        let route = match session.connection_state() {
            HostConnectionState::Connected { active_route, .. } => active_route,
            _ => return Err("disconnected during test".into()),
        };
        session.shutdown();
        let HostResponse::HostStatus(status) = resp? else {
            return Err("unexpected HostStatus response".into());
        };
        Ok(HostTestOutcome {
            host_id: status.host_id,
            host_name: status.host_name.clone(),
            os: status.os,
            arch: status.arch,
            route,
            rtt_ms: start.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
            status,
        })
    }

    pub async fn pair_tailscale_host(
        &self,
        wss_url: String,
        code: String,
        label: String,
    ) -> Result<RemoteHostRecord, String> {
        let store = CredentialStore::in_dir(cred_store_dir(self.profile_dir()));
        let cred = self
            .run_tokio(async move {
                pair_with_host(
                    &wss_url,
                    &code,
                    &label,
                    &store,
                    &TlsClientOptions::default(),
                )
                .await
            })
            .await?;
        let prefs = self.remote_hosts_preferences().unwrap_or_default();
        self.upsert_remote_host(RemoteHostRecord {
            host_id: cred.host_id.to_string(),
            display_name: cred.host_name,
            routes: vec![RemoteHostRoute::TailscaleServeWss { url: cred.wss_url }],
            preferred_route_kind: Some("tailscaleServeWss".into()),
            os_kind: RemoteHostOsKind::parse(cred.os.as_str()),
            arch: RemoteHostArch::parse(cred.arch.as_str()),
            tailnet_name: None,
            always_on: true,
            auto_connect: true,
            idle_shutdown_policy: IdleShutdownPolicy::KeepAlive,
            max_access_mode: SessionAccessMode::Auto,
            connect_timeout_secs: prefs.default_connect_timeout_secs,
            last_seen_ms: Some(now_millis()),
            cached_summary: None,
        })
        .map_err(|e| e.to_string())
    }

    async fn call_session_by_id(
        &self,
        host_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, String> {
        let entry = lock(&self.inner.remote_hosts.sessions)
            .get(host_id)
            .cloned()
            .ok_or_else(|| "remote host is not connected".to_owned())?;
        entry
            .session
            .call(&self.inner.remote_hosts.client_id, req)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn remote_host_status(&self, host_id: &str) -> Result<HostStatusResponse, String> {
        match self
            .call_session_by_id(host_id, HostRequest::HostStatus)
            .await?
        {
            HostResponse::HostStatus(st) => Ok(st),
            _ => Err("unexpected HostStatus response".into()),
        }
    }

    pub async fn stop_remote_host_daemon(&self, host_id: &str, force: bool) -> Result<(), String> {
        self.call_session_by_id(host_id, HostRequest::GracefulStop { force })
            .await?;
        self.disconnect_remote_host(host_id)
    }

    pub async fn restart_remote_host_daemon(
        &self,
        host_id: &str,
    ) -> Result<HostStatusResponse, String> {
        if lock(&self.inner.remote_hosts.sessions).contains_key(host_id) {
            let _ = self.stop_remote_host_daemon(host_id, true).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let rec = self.connect_remote_host(host_id).await?;
        self.remote_host_status(&rec.host_id).await
    }
}
