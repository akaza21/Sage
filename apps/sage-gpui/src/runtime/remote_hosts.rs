//! Remote host management, discovery, and connection lifecycle on `BackendRuntime`.

mod daemon;
mod local_helper;
mod ops;
mod sign_in;
pub(super) mod transport;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_acp_store::ListedThread;
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::host_manager::{HandshakeHostInfo, HostManager};
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::ssh_config::{DiscoveredSshHost, parse_default_ssh_config};
use sage_remote_transport::tailscale_discovery::{TailscaleStatus, probe_tailscale_peers};
use sage_remote_transport::tailscale_transport::{CredentialStore, cred_store_dir};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord, RemoteHostsPreferences,
};
use uuid::Uuid;

pub use self::sign_in::SignInQuestion;
use self::transport::{ActiveRemoteSession, RemoteConnector, lock};
pub use self::transport::{
    HostTestOutcome, friendly_connect_error, to_store_arch, to_store_os, to_wire_route,
};
pub(super) use self::transport::{RemoteHostClientState, hydrate_host_manager};
use super::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    pub fn host_manager(&self) -> &Arc<HostManager> {
        &self.inner.host_manager
    }

    pub fn list_remote_hosts(&self) -> AppResult<Vec<RemoteHostRecord>> {
        self.settings().list_remote_hosts()
    }

    pub(crate) fn kept_remote_threads(&self, iid: HostInstanceId) -> Vec<ListedThread> {
        let kept = self.settings().remote_host_threads(&iid.to_string());
        kept.unwrap_or_else(|error| {
            tracing::warn!(%error, "the kept threads of a remote computer were not read");
            Vec::new()
        })
    }

    pub(crate) fn keep_remote_threads(&self, iid: HostInstanceId, threads: Vec<ListedThread>) {
        let rt = self.clone();
        lock(&self.inner.remote_hosts.threads_to_keep).insert(iid, threads);
        self.tokio_handle().spawn_blocking(move || {
            let hosts = &rt.inner.remote_hosts;
            let _one_at_a_time = lock(&hosts.keeping_threads);
            let Some(threads) = lock(&hosts.threads_to_keep).remove(&iid) else {
                return;
            };
            let kept = rt
                .settings()
                .save_remote_host_threads(&iid.to_string(), threads);
            if let Err(error) = kept {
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

    pub fn discover_ssh_config_hosts(&self) -> Result<Vec<DiscoveredSshHost>, String> {
        parse_default_ssh_config().map_err(|e| e.to_string())
    }

    pub async fn probe_tailscale_peers(&self) -> Result<TailscaleStatus, String> {
        self.run_tokio(probe_tailscale_peers()).await
    }

    pub(super) async fn run_tokio<F, T, E>(&self, fut: F) -> Result<T, String>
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
        let idle_exit_secs =
            (rec.idle_shutdown_policy == IdleShutdownPolicy::KeepAlive).then_some(0);
        let conn = Arc::new(RemoteConnector {
            routes,
            expected: expected_host_id,
            timeout: rec.connect_timeout_secs,
            profile: self.profile_dir().to_path_buf(),
            idle_exit_secs,
            pinned_tailnet: rec.tailnet_name.clone(),
            computer: rec.display_name.clone(),
            sign_in: Arc::clone(&self.inner.remote_hosts.sign_in),
            on_stage: self.stage_notes(&rec.host_id),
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

    fn stage_notes(&self, host_id: &str) -> Arc<dyn Fn(BootstrapStage) + Send + Sync> {
        let hosts = Arc::downgrade(&self.inner);
        let host_id = host_id.to_owned();
        Arc::new(move |stage| {
            let Some(inner) = hosts.upgrade() else {
                return;
            };
            if let Some(state) = lock(&inner.remote_hosts.transient).get_mut(&host_id)
                && matches!(
                    state,
                    HostConnectionState::Connecting { .. }
                        | HostConnectionState::Bootstrapping { .. }
                )
            {
                *state = HostConnectionState::Bootstrapping { stage };
            }
            let _ = inner.runtime_events.send(RuntimeEvent::ConnectionChanged);
        })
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

    pub fn mark_host_connecting(&self, host_id: &str) {
        if let Ok(Some(rec)) = self.settings().get_remote_host(host_id)
            && let Some(route) = rec.routes.first().and_then(|r| to_wire_route(r).ok())
        {
            lock(&self.inner.remote_hosts.transient).insert(
                rec.host_id,
                HostConnectionState::Connecting { route, attempt: 1 },
            );
        }
    }

    pub fn host_connection_states(&self) -> HashMap<String, HostConnectionState> {
        let mut out = lock(&self.inner.remote_hosts.transient).clone();
        for (k, v) in lock(&self.inner.remote_hosts.sessions).iter() {
            out.insert(k.clone(), v.session.connection_state());
        }
        out
    }

    pub fn clear_failed_host_state(&self, host_id: &str) {
        let mut transient = lock(&self.inner.remote_hosts.transient);
        if matches!(
            transient.get(host_id),
            Some(HostConnectionState::Failed { .. })
        ) {
            transient.remove(host_id);
        }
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
        let session = match self
            .open_session(&rec, self.inner.remote_hosts.client_id.clone())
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
        let _ = session
            .call(
                &self.inner.remote_hosts.client_id,
                HostRequest::SetMaxAccessMode {
                    max_access_mode: Some(promoted.max_access_mode),
                },
            )
            .await;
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
        let event_bridge = self.bridge_session_events(iid, &session);
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            session,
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
            lock(&self.inner.remote_hosts.root_paths_cache)
                .retain(|(iid, _), _| *iid != entry.instance_id);
            lock(&self.inner.remote_hosts.repo_snapshots)
                .retain(|(iid, _), _| *iid != entry.instance_id);
            lock(&self.inner.remote_hosts.project_hosts).retain(|_, iid| *iid != entry.instance_id);
            lock(&self.inner.remote_hosts.refreshing_repos)
                .retain(|(iid, _)| *iid != entry.instance_id);
            if let Some(abort) = lock(&entry.event_bridge).take() {
                abort.abort();
            }
            entry.session.shutdown();
        }
        lock(&self.inner.remote_hosts.transient).remove(host_id);
        Ok(())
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

    pub fn remote_host_machine_name(&self, host_id: HostInstanceId) -> Option<String> {
        lock(&self.inner.remote_hosts.by_instance)
            .get(&host_id)
            .and_then(|e| e.session.host_name())
    }

    pub fn hurry_reconnects(&self) {
        for entry in lock(&self.inner.remote_hosts.sessions).values() {
            entry.session.reconnect_now();
        }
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

    pub async fn test_remote_host(
        &self,
        record: RemoteHostRecord,
    ) -> Result<HostTestOutcome, String> {
        let start = Instant::now();
        let (session, _) = self
            .open_session(&record, format!("test-{}", Uuid::new_v4()))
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
}
