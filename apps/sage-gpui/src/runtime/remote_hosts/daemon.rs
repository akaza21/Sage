//! Remote host daemon control, Tailscale pairing, and test-session hook on `BackendRuntime`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::time::now_millis;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostStatusResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::TransportConnector;
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TlsClientOptions, cred_store_dir, pair_with_host,
};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute,
};
use tokio::sync::broadcast::error::RecvError;

use super::transport::{ActiveRemoteSession, lock};
use crate::runtime::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    pub async fn sync_remote_host_max_access_mode(
        &self,
        host_id: &str,
        max_access_mode: Option<SessionAccessMode>,
    ) -> Result<(), String> {
        self.call_session_by_id(host_id, HostRequest::SetMaxAccessMode { max_access_mode })
            .await
            .map(|_| ())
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
            tailnet_name: cred.tailnet_name,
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
            let _ = self
                .tokio_handle()
                .spawn(async { tokio::time::sleep(Duration::from_millis(250)).await })
                .await;
        }
        let rec = self.connect_remote_host(host_id).await?;
        self.remote_host_status(&rec.host_id).await
    }

    #[doc(hidden)]
    pub async fn connect_test_remote_session(
        &self,
        rec: RemoteHostRecord,
        connector: Arc<dyn TransportConnector>,
    ) -> Result<HostInstanceId, String> {
        let expected = HostInstanceId::parse(&rec.host_id).ok();
        let cfg = SessionConfig {
            client_id: self.inner.remote_hosts.client_id.clone(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            expected_host_id: expected,
            auth_proof: None,
            ping_cohort: None,
        };
        let session = self
            .tokio_handle()
            .spawn(async move { RemoteHostSession::connect_once(connector, cfg).await })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let iid = session.host_instance_id();
        let mut rx = session.subscribe();
        let tx = self.inner.runtime_events.clone();
        let bridge = self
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
            socks_proxy: tokio::sync::Mutex::new(None),
            event_bridge: Mutex::new(Some(bridge)),
        });
        lock(&self.inner.remote_hosts.sessions).insert(rec.host_id, Arc::clone(&entry));
        lock(&self.inner.remote_hosts.by_instance).insert(iid, entry);
        Ok(iid)
    }
}
