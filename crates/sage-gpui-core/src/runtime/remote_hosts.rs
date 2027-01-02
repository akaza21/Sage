//! Remote host management, discovery, and connection lifecycle on `BackendRuntime`.

mod connecting;
mod connection_try;
mod connector;
mod daemon;
mod dev_ports;
mod local_helper;
mod ops;
mod sign_in;
mod terminals;
pub(super) mod transport;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_acp_store::ListedThread;
use sage_core::error::AppResult;
use sage_host_protocol::frame::HostCapabilities;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectionState, RouteKind};
use sage_remote_transport::host_manager::ConnectPhaseTimings;
use sage_remote_transport::host_manager::HostManager;
use sage_remote_transport::session_mux::SessionTraffic;
use sage_remote_transport::ssh_config::{DiscoveredSshHost, parse_default_ssh_config};
use sage_remote_transport::tailscale_discovery::{TailscaleStatus, probe_tailscale_peers};
use sage_remote_transport::tailscale_transport::{CredentialStore, cred_store_dir};
use sage_workbench_store::{RemoteHostRecord, RemoteHostsPreferences};

pub use self::sign_in::SignInQuestion;
use self::transport::lock;
pub use self::transport::{
    HostTestOutcome, friendly_connect_error, to_store_arch, to_store_os, to_wire_route,
};
pub(super) use self::transport::{RemoteChatAccess, RemoteHostClientState, hydrate_host_manager};
use super::BackendRuntime;

const PAUSE_BETWEEN_THREAD_LISTS: Duration = Duration::from_secs(5);

impl BackendRuntime {
    pub fn host_manager(&self) -> &Arc<HostManager> {
        &self.inner.host_manager
    }

    pub fn list_remote_hosts(&self) -> AppResult<Vec<RemoteHostRecord>> {
        self.settings().list_remote_hosts()
    }

    pub(crate) fn keep_remote_threads(&self, iid: HostInstanceId, threads: Vec<ListedThread>) {
        let hosts = &self.inner.remote_hosts;
        let is_planned = lock(&hosts.threads_to_keep).insert(iid, threads).is_some();
        if is_planned {
            return;
        }
        let kept_at = lock(&hosts.threads_kept_at).get(&iid).copied();
        let pause = kept_at.map_or(Duration::ZERO, |at| {
            PAUSE_BETWEEN_THREAD_LISTS.saturating_sub(at.elapsed())
        });
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            tokio::time::sleep(pause).await;
            let kept = tokio::task::spawn_blocking(move || {
                let hosts = &rt.inner.remote_hosts;
                lock(&hosts.threads_kept_at).insert(iid, Instant::now());
                let Some(threads) = lock(&hosts.threads_to_keep).remove(&iid) else {
                    return Ok(());
                };
                rt.settings()
                    .save_remote_host_threads(&iid.to_string(), threads)
            });
            if let Ok(Err(error)) = kept.await {
                tracing::warn!(%error, "the threads of a remote computer were not kept");
            }
        });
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

    pub fn discover_ssh_config_hosts(&self) -> AppResult<Vec<DiscoveredSshHost>> {
        parse_default_ssh_config()
            .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))
    }

    pub async fn probe_tailscale_peers(&self) -> AppResult<TailscaleStatus> {
        self.run_tokio(probe_tailscale_peers()).await
    }

    pub(super) async fn run_tokio<F, T, E>(&self, fut: F) -> AppResult<T>
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + 'static,
        E: std::fmt::Display + Send + 'static,
    {
        self.tokio_handle()
            .spawn(fut)
            .await
            .map_err(|e| sage_core::error::AppError::TaskInterrupted(e.to_string()))?
            .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))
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
        let _ = self.disconnect_and_end_terminals(host_id);
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            let _ = CredentialStore::in_dir(cred_store_dir(self.profile_dir())).delete(iid);
            lock(&self.inner.remote_hosts.project_hosts).retain(|_, owner| *owner != iid);
        }
        let record = self.settings().get_remote_host(host_id).ok().flatten();
        for route in record.iter().flat_map(|record| &record.routes) {
            if let Some(target) = to_wire_route(route)
                .ok()
                .as_ref()
                .and_then(RouteKind::ssh_target)
            {
                self.inner.remote_hosts.sign_in.forget(target);
            }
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

    pub fn is_remote_host_connected(&self, host_id: HostInstanceId) -> bool {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .is_some_and(|e| {
                matches!(
                    e.session.connection_state(),
                    HostConnectionState::Connected { .. }
                )
            })
    }

    /// Live RTT in milliseconds for a connected remote host, seeded immediately from the
    /// `Hello`/`HelloAck` handshake before the first Ping/Pong probe completes.
    pub fn remote_host_rtt_ms(&self, host_id: HostInstanceId) -> Option<u32> {
        let entry = lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .cloned()?;
        match entry.session.connection_state() {
            HostConnectionState::Connected { rtt_ms, .. } => rtt_ms.or_else(|| {
                entry
                    .session
                    .hello_rtt_ms()
                    .map(|ms| u32::try_from(ms.max(1)).unwrap_or(u32::MAX))
            }),
            _ => None,
        }
    }

    pub(crate) fn remote_settings_write_generation(&self) -> u64 {
        self.settings().write_generation()
    }

    pub fn remote_host_signs_agents_in(&self, host_id: HostInstanceId) -> bool {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .is_some_and(|entry| entry.session.capabilities().agent_login)
    }

    pub fn remote_host_searches_artifacts(&self, host_id: HostInstanceId) -> bool {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .is_some_and(|entry| entry.session.capabilities().artifact_search)
    }

    pub fn remote_host_machine_name(&self, host_id: HostInstanceId) -> Option<String> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .and_then(|e| e.session.host_name())
    }

    pub fn remote_host_traffic(&self, host_id: &str) -> SessionTraffic {
        lock(&self.inner.remote_hosts.sessions)
            .get(host_id)
            .map(|entry| entry.session.traffic())
            .unwrap_or_default()
    }

    pub fn check_connections(&self) {
        for entry in lock(&self.inner.remote_hosts.sessions).values() {
            entry.session.check_connection();
        }
    }

    pub fn remote_host_capabilities(&self, host_id: HostInstanceId) -> Option<HostCapabilities> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .map(|entry| entry.session.capabilities())
    }

    pub fn remote_host_needs_resync_after_connect(&self, host_id: HostInstanceId) -> bool {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .is_none_or(|entry| entry.session.needs_resync_after_connect())
    }

    pub fn remote_host_session_generation(&self, host_id: HostInstanceId) -> Option<u64> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .map(|entry| entry.generation)
    }

    pub fn remote_host_last_connect_timings(&self, host_id: &str) -> Option<ConnectPhaseTimings> {
        lock(&self.inner.remote_hosts.last_connect_timings)
            .get(host_id)
            .cloned()
    }

    pub fn connected_remote_host_ids(&self) -> Vec<HostInstanceId> {
        lock(&self.inner.remote_hosts.by_instance)
            .iter()
            .filter(|(_, e)| {
                matches!(
                    e.session.connection_state(),
                    HostConnectionState::Connected { .. }
                )
            })
            .map(|(iid, _)| *iid)
            .collect()
    }
}
