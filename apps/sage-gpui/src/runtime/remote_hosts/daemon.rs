//! Remote host daemon control, Tailscale pairing, and test-session hook on `BackendRuntime`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, HostStatusResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::TransportConnector;
use sage_remote_transport::tailscale_transport::{
    CredentialStore, PairedHostCredential, TlsClientOptions, cred_store_dir, pair_with_host,
};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute,
};

use super::transport::{ActiveRemoteSession, NOT_CONNECTED, lock, map_rpc_err};
use crate::runtime::BackendRuntime;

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
        self.save_paired_computer(cred).map_err(|e| e.to_string())
    }

    /// A computer that is saved already gets the address, and keeps its name, other addresses and
    /// choices.
    pub fn save_paired_computer(&self, cred: PairedHostCredential) -> AppResult<RemoteHostRecord> {
        let host_id = cred.host_id.to_string();
        let address = RemoteHostRoute::TailscaleServeWss { url: cred.wss_url };
        if let Some(mut saved) = self.settings().get_remote_host(&host_id)? {
            saved
                .routes
                .retain(|route| route.kind_name() != address.kind_name());
            saved.routes.push(address);
            saved.os_kind = RemoteHostOsKind::parse(cred.os.as_str()).or(saved.os_kind);
            saved.arch = RemoteHostArch::parse(cred.arch.as_str()).or(saved.arch);
            saved.tailnet_name = cred.tailnet_name.or(saved.tailnet_name);
            saved.last_seen_ms = Some(now_millis());
            return self.upsert_remote_host(saved);
        }
        let prefs = self.remote_hosts_preferences().unwrap_or_default();
        self.upsert_remote_host(RemoteHostRecord {
            host_id,
            display_name: cred.host_name,
            routes: vec![address],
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
    }

    async fn call_session_by_id(
        &self,
        host_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, String> {
        let answer = self.ask_session(host_id, req).await;
        answer.map_err(|e| map_rpc_err(e).public_message())
    }

    async fn ask_session(
        &self,
        host_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, HostRpcError> {
        let entry = lock(&self.inner.remote_hosts.sessions)
            .get(host_id)
            .cloned();
        let entry = entry.ok_or_else(|| HostRpcError::Disconnected {
            message: NOT_CONNECTED.to_owned(),
        })?;
        let client_id = &self.inner.remote_hosts.client_id;
        entry.session.call(client_id, req).await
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

    /// Answers `false` when Sage there is still in use and was not told to stop anyway.
    pub async fn stop_remote_host_daemon(
        &self,
        host_id: &str,
        force: bool,
    ) -> Result<bool, String> {
        let stop = HostRequest::GracefulStop { force };
        match self.ask_session(host_id, stop).await {
            Ok(_) => self.disconnect_remote_host(host_id).map(|()| true),
            Err(HostRpcError::HostBusy { .. }) if !force => Ok(false),
            Err(HostRpcError::Conflict { message }) => Err(message),
            Err(error) => Err(map_rpc_err(error).public_message()),
        }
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
        let rec = self.connect_remote_host(host_id, true, true).await;
        let rec = rec.map_err(|error| error.to_string())?;
        let rec = rec.ok_or_else(|| NOT_CONNECTED.to_owned())?;
        self.remote_host_status(&rec.host_id).await
    }

    #[doc(hidden)]
    pub fn fail_test_host(&self, host_id: &str, error: HostConnectError) {
        let failed = HostConnectionState::Failed { error };
        lock(&self.inner.remote_hosts.transient).insert(host_id.to_owned(), failed);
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
        };
        let session = self
            .tokio_handle()
            .spawn(async move { RemoteHostSession::connect_once(connector, cfg).await })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let iid = session.host_instance_id();
        let event_bridge = self.bridge_session_events(iid, &session);
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            session,
            socks_proxy: tokio::sync::Mutex::new(None),
            event_bridge: Mutex::new(Some(event_bridge)),
        });
        lock(&self.inner.remote_hosts.sessions).insert(rec.host_id, Arc::clone(&entry));
        lock(&self.inner.remote_hosts.by_instance).insert(iid, entry);
        Ok(iid)
    }
}
