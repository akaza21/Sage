//! Connecting to a saved computer, one try at a time, and ending the connection.

use std::collections::hash_map::Entry;
use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_core::time::now_millis;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState};
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::host_manager::HandshakeHostInfo;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::connection_try::ConnectionTry;
use super::transport::{
    ActiveRemoteSession, HostTestOutcome, RemoteConnector, lock, to_wire_route,
};
use crate::runtime::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    async fn open_session(
        &self,
        rec: &RemoteHostRecord,
        client_id: String,
        may_ask: bool,
        stopped: impl Future<Output = ()> + Send + 'static,
    ) -> Result<Arc<RemoteHostSession>, HostConnectError> {
        let routes = rec
            .routes
            .iter()
            .map(to_wire_route)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| HostConnectError::Transport(err.public_message()))?;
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
            may_ask_person: AtomicBool::new(may_ask),
            on_stage: self.stage_notes(&rec.host_id),
            last_route: std::sync::Mutex::default(),
        });
        let cfg = SessionConfig {
            client_id,
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            expected_host_id,
            auth_proof: None,
        };
        let connect = async move {
            tokio::select! {
                session = RemoteHostSession::connect_once(conn, cfg) => session,
                () = stopped => Err(HostConnectError::SignInCancelled.into()),
            }
        };
        let session = self.tokio_handle().spawn(connect).await;
        let session = session.map_err(|e| HostConnectError::Transport(e.to_string()))?;
        session.map_err(HostConnectError::from)
    }

    fn stage_notes(&self, host_id: &str) -> Arc<dyn Fn(BootstrapStage) + Send + Sync> {
        let hosts = Arc::downgrade(&self.inner);
        let host_id = host_id.to_owned();
        Arc::new(move |stage| {
            let Some(inner) = hosts.upgrade() else {
                return;
            };
            if let Some(state) = lock(&inner.remote_hosts.transient).get_mut(&host_id) {
                let shows_steps = match state {
                    HostConnectionState::Connecting { .. }
                    | HostConnectionState::Bootstrapping { .. } => true,
                    HostConnectionState::Failed {
                        error: HostConnectError::HelperInTheWay(_),
                    } => stage != BootstrapStage::CheckingBinary,
                    _ => false,
                };
                if shows_steps {
                    *state = HostConnectionState::Bootstrapping { stage };
                }
            }
            let _ = inner.runtime_events.send(RuntimeEvent::ConnectingStep);
        })
    }

    pub fn mark_host_connecting(&self, host_id: &str) {
        if lock(&self.inner.remote_hosts.connecting).contains_key(host_id) {
            return;
        }
        if let Ok(Some(rec)) = self.settings().get_remote_host(host_id)
            && let Some(route) = rec.routes.first().and_then(|r| to_wire_route(r).ok())
        {
            self.drop_failed_session(host_id);
            let mut transient = lock(&self.inner.remote_hosts.transient);
            let is_in_the_way = matches!(
                transient.get(host_id),
                Some(HostConnectionState::Failed {
                    error: HostConnectError::HelperInTheWay(_)
                })
            );
            if !is_in_the_way {
                transient.insert(
                    rec.host_id,
                    HostConnectionState::Connecting { route, attempt: 1 },
                );
            }
        }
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

    fn drop_failed_session(&self, host_id: &str) {
        let mut sessions = lock(&self.inner.remote_hosts.sessions);
        let failed = sessions.get(host_id).is_some_and(|entry| {
            matches!(
                entry.session.connection_state(),
                HostConnectionState::Failed { .. }
            )
        });
        if failed && let Some(entry) = sessions.remove(host_id) {
            lock(&self.inner.remote_hosts.by_instance).remove(&entry.instance_id);
            self.end_session(&entry);
        }
    }

    pub async fn connect_remote_host(
        &self,
        host_id: &str,
        may_ask: bool,
        is_wanted_now: bool,
    ) -> Result<Option<RemoteHostRecord>, HostConnectError> {
        let rec = self
            .settings()
            .get_remote_host(host_id)
            .map_err(|e| HostConnectError::Transport(e.to_string()))?
            .ok_or_else(|| HostConnectError::Transport("remote host not found".to_owned()))?;
        self.mark_host_connecting(&rec.host_id);
        let hosts = &self.inner.remote_hosts;
        let try_id = Uuid::new_v4();
        let (stop, stopped) = oneshot::channel::<()>();
        let own_try = ConnectionTry {
            id: try_id,
            may_ask,
            _stop: stop,
        };
        match lock(&hosts.connecting).entry(rec.host_id.clone()) {
            Entry::Occupied(mut running) if is_wanted_now && !running.get().may_ask => {
                running.insert(own_try);
            }
            Entry::Occupied(_) => return Ok(None),
            Entry::Vacant(entry) => {
                entry.insert(own_try);
            }
        }
        let finish_try = || match lock(&hosts.connecting).entry(rec.host_id.clone()) {
            Entry::Occupied(entry) if entry.get().id == try_id => {
                entry.remove();
                true
            }
            _ => false,
        };
        let stopped = async move {
            let _ = stopped.await;
        };
        let opened = self
            .open_session(&rec, hosts.client_id.clone(), may_ask, stopped)
            .await;
        let session = match opened {
            Ok(session) => session,
            Err(_) if !finish_try() => return Ok(None),
            Err(error) => {
                let mut transient = lock(&hosts.transient);
                let shows_steps = transient
                    .get(&rec.host_id)
                    .is_some_and(HostConnectionState::is_connecting);
                if may_ask || shows_steps || !matches!(error, HostConnectError::SignInCancelled) {
                    let error = error.clone();
                    transient.insert(rec.host_id.clone(), HostConnectionState::Failed { error });
                }
                return Err(error);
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
        if !finish_try() {
            session.shutdown();
            return Ok(None);
        }
        if let Some(old) = lock(&self.inner.remote_hosts.sessions).remove(&rec.host_id) {
            self.end_session(&old);
        }
        self.start_session(promoted.host_id.clone(), session);
        lock(&self.inner.remote_hosts.transient).remove(&rec.host_id);
        let saved = self.settings().get_remote_host(&promoted.host_id);
        Ok(Some(saved.ok().flatten().unwrap_or(promoted)))
    }

    pub fn disconnect_remote_host(&self, host_id: &str) -> sage_core::error::AppResult<()> {
        lock(&self.inner.remote_hosts.connecting).remove(host_id);
        if let Some(entry) = lock(&self.inner.remote_hosts.sessions).remove(host_id) {
            lock(&self.inner.remote_hosts.by_instance).remove(&entry.instance_id);
            lock(&self.inner.remote_hosts.root_paths_cache)
                .retain(|(iid, _), _| *iid != entry.instance_id);
            lock(&self.inner.remote_hosts.repo_snapshots)
                .retain(|(iid, _), _| *iid != entry.instance_id);
            self.release_shared_projects(entry.instance_id);
            lock(&self.inner.remote_hosts.refreshing_repos)
                .retain(|(iid, _)| *iid != entry.instance_id);
            if let Some(abort) = lock(&entry.event_bridge).take() {
                abort.abort();
            }
            self.end_session(&entry);
        }
        lock(&self.inner.remote_hosts.transient).remove(host_id);
        Ok(())
    }

    pub(crate) fn disconnect_and_end_terminals(
        &self,
        host_id: &str,
    ) -> sage_core::error::AppResult<()> {
        self.disconnect_remote_host(host_id)?;
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            lock(&self.inner.remote_hosts.open_terminals).remove(&iid);
            lock(&self.inner.remote_hosts.closed_while_away).remove(&iid);
        }
        Ok(())
    }

    pub(super) fn start_session(&self, host_id: String, session: Arc<RemoteHostSession>) {
        let iid = session.host_instance_id();
        let event_bridge = self.bridge_session_events(iid, &session);
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            session,
            socks_proxy: tokio::sync::Mutex::new(None),
            event_bridge: Mutex::new(Some(event_bridge)),
        });
        let old = lock(&self.inner.remote_hosts.sessions).insert(host_id, Arc::clone(&entry));
        if let Some(old) = old {
            self.end_session(&old);
        }
        lock(&self.inner.remote_hosts.by_instance).insert(iid, Arc::clone(&entry));
        let terminals = lock(&self.inner.remote_hosts.open_terminals).remove(&iid);
        if let Some(terminals) = terminals {
            entry.session.take_over_terminals(terminals);
        }
        self.close_terminals_closed_while_away();
    }

    fn end_session(&self, entry: &ActiveRemoteSession) {
        entry.session.shutdown();
        let terminals = entry.session.release_terminals();
        lock(&self.inner.remote_hosts.open_terminals)
            .entry(entry.instance_id)
            .or_default()
            .extend(terminals);
    }

    pub async fn test_remote_host(
        &self,
        record: RemoteHostRecord,
    ) -> sage_core::error::AppResult<HostTestOutcome> {
        use sage_core::error::AppError;
        let session = self
            .open_session(
                &record,
                format!("test-{}", Uuid::new_v4()),
                true,
                std::future::pending(),
            )
            .await
            .map_err(|e| AppError::ComputerDidNotAnswer(e.to_string()))?;
        let start = Instant::now();
        let resp = session
            .call("test-probe", HostRequest::HostStatus)
            .await
            .map_err(|e| AppError::ComputerDidNotAnswer(e.to_string()));
        let rtt_ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let route = match session.connection_state() {
            HostConnectionState::Connected { active_route, .. } => active_route,
            _ => {
                return Err(AppError::ComputerDidNotAnswer(
                    "disconnected during test".into(),
                ));
            }
        };
        session.shutdown();
        let HostResponse::HostStatus(status) = resp? else {
            return Err(AppError::InvalidRequest(
                "unexpected HostStatus response".into(),
            ));
        };
        Ok(HostTestOutcome {
            host_id: status.host_id,
            host_name: status.host_name.clone(),
            os: status.os,
            arch: status.arch,
            route,
            rtt_ms,
            status,
        })
    }
}
