//! Single-flight remote host connection lifecycle, HelloAck metadata reuse, and teardown (`#1413`).

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_core::time::now_millis;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState};
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::host_manager::ConnectPhaseTimings;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord,
};
use uuid::Uuid;

use super::connection_try::{ConnectedRemoteHost, build_connect_dedupe_key};
use super::dev_ports::RemoteDevPortsCache;
use super::ops::AbortOnDrop;
use super::transport::{
    ActiveRemoteSession, HostTestOutcome, RemoteConnector, from_store_arch, from_store_os, lock,
    to_wire_route,
};
use crate::runtime::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    async fn open_session(
        &self,
        rec: &RemoteHostRecord,
        client_id: String,
        may_ask: Arc<AtomicBool>,
        stopped: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(Arc<RemoteHostSession>, ConnectPhaseTimings), HostConnectError> {
        let routes = rec
            .routes
            .iter()
            .map(to_wire_route)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| HostConnectError::Transport(err.public_message()))?;
        let expected_host_id = HostInstanceId::parse(&rec.host_id).ok();
        let idle_exit_secs =
            (rec.idle_shutdown_policy == IdleShutdownPolicy::KeepAlive).then_some(0);
        let known_target = rec
            .os_kind
            .zip(rec.arch)
            .map(|(os, arch)| (from_store_os(os), from_store_arch(arch)));
        let conn = Arc::new(RemoteConnector {
            routes,
            expected: expected_host_id,
            timeout: rec.connect_timeout_secs,
            profile: self.profile_dir().to_path_buf(),
            idle_exit_secs,
            pinned_tailnet: rec.tailnet_name.clone(),
            computer: rec.display_name.clone(),
            sign_in: Arc::clone(&self.inner.remote_hosts.sign_in),
            may_ask_person: may_ask,
            on_stage: self.stage_notes(&rec.host_id),
            last_route: Mutex::default(),
            known_target: Mutex::new(known_target),
            phase_timings: Mutex::default(),
        });
        let conn_ref = Arc::clone(&conn);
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
        let task = self.tokio_handle().spawn(connect);
        let _abort_on_drop = AbortOnDrop(task.abort_handle());
        let joined = task.await;
        let mut timings = lock(&conn_ref.phase_timings).clone();
        let err = match joined {
            Ok(Ok(session)) => {
                timings.hello_ms = session.hello_rtt_ms().unwrap_or(0);
                return Ok((session, timings));
            }
            Ok(Err(err)) => {
                conn_ref.invalidate_helper_cache_on_error(&err);
                HostConnectError::from(err)
            }
            Err(join_err) => HostConnectError::Transport(join_err.to_string()),
        };
        lock(&self.inner.remote_hosts.last_connect_timings).insert(rec.host_id.clone(), timings);
        Err(err)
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
        let rh = &self.inner.remote_hosts;
        if rh.connect_gate.has_in_flight_for_host(host_id) {
            return;
        }
        if let Ok(Some(rec)) = self.settings().get_remote_host(host_id)
            && let Some(route) = rec.routes.first().and_then(|r| to_wire_route(r).ok())
        {
            self.drop_failed_session(host_id);
            let mut transient = lock(&rh.transient);
            let in_way = matches!(
                transient.get(host_id),
                Some(HostConnectionState::Failed {
                    error: HostConnectError::HelperInTheWay(_)
                })
            );
            if !in_way {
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
        let rh = &self.inner.remote_hosts;
        let mut sessions = lock(&rh.sessions);
        let failed = sessions.get(host_id).is_some_and(|e| {
            matches!(
                e.session.connection_state(),
                HostConnectionState::Failed { .. }
            )
        });
        if failed && let Some(entry) = sessions.remove(host_id) {
            lock(&rh.by_instance).remove(&entry.instance_id);
            self.end_session(&entry);
        }
    }

    /// Connects to a saved remote host using single-flight attempt sharing (`#1413`).
    /// Concurrent callers with matching `(host_id, routes, credential_fingerprint)` join the
    /// active attempt and promote silent -> interactive sign-in without restarting the dial.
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
        let routes = rec
            .routes
            .iter()
            .map(to_wire_route)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| HostConnectError::Transport(e.public_message()))?;
        self.mark_host_connecting(&rec.host_id);
        let dedupe_key = build_connect_dedupe_key(self.profile_dir(), &rec, &routes);
        let gate = Arc::clone(&self.inner.remote_hosts.connect_gate);
        let promote_ask = may_ask || is_wanted_now;
        let rt = self.clone();
        let rec_for_task = rec.clone();
        let join = self.tokio_handle().spawn(async move {
            gate.join_or_start(dedupe_key, promote_ask, move |ctx| {
                let (ask_flag, cancel_rx) = ctx.into_parts();
                async move {
                    rt.execute_connect_attempt(rec_for_task, ask_flag, cancel_rx)
                        .await
                }
            })
            .await
        });
        let _abort_on_drop = AbortOnDrop(join.abort_handle());
        let joined = join
            .await
            .map_err(|e| HostConnectError::Transport(e.to_string()))?;
        match joined {
            Ok((connected, shared_in_flight)) => {
                if shared_in_flight {
                    lock(&self.inner.remote_hosts.last_connect_timings)
                        .entry(connected.record.host_id.clone())
                        .and_modify(|t| t.shared_in_flight = true);
                }
                Ok(Some(connected.record))
            }
            Err(error) => {
                let mut transient = lock(&self.inner.remote_hosts.transient);
                let shows_steps = transient
                    .get(&rec.host_id)
                    .is_some_and(HostConnectionState::is_connecting);
                if may_ask || shows_steps || !matches!(error, HostConnectError::SignInCancelled) {
                    transient.insert(
                        rec.host_id.clone(),
                        HostConnectionState::Failed {
                            error: error.clone(),
                        },
                    );
                }
                Err(error)
            }
        }
    }

    async fn execute_connect_attempt(
        &self,
        rec: RemoteHostRecord,
        may_ask: Arc<AtomicBool>,
        cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<ConnectedRemoteHost, HostConnectError> {
        let started = Instant::now();
        let stopped = async move {
            let _ = cancel_rx.await;
        };
        let client_id = self.inner.remote_hosts.client_id.clone();
        let (session, timings) = self.open_session(&rec, client_id, may_ask, stopped).await?;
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

        // Populate OS/arch and HostManager directly from HelloAck — 0 post-Hello HostStatus RTT (#1413).
        let _ = self.settings().update_remote_host_runtime_cache(
            &promoted.host_id,
            now_millis(),
            session
                .os()
                .and_then(|o| RemoteHostOsKind::parse(o.as_str())),
            session
                .arch()
                .and_then(|a| RemoteHostArch::parse(a.as_str())),
            None,
        );
        if let Some(mut info) =
            session.handshake_host_info(promoted.display_name.clone(), None, Some(iid))
        {
            info.always_on = promoted.always_on;
            let _ = self.inner.host_manager.merge_on_handshake(info);
        }

        if let Some(old) = lock(&self.inner.remote_hosts.sessions).remove(&rec.host_id) {
            self.end_session(&old);
        }
        {
            let mut timing_map = lock(&self.inner.remote_hosts.last_connect_timings);
            if rec.host_id != promoted.host_id {
                timing_map.remove(&rec.host_id);
            }
            timing_map.insert(promoted.host_id.clone(), timings);
        }
        self.start_session_at(promoted.host_id.clone(), Arc::clone(&session), started);
        lock(&self.inner.remote_hosts.transient).remove(&rec.host_id);
        let saved = self
            .settings()
            .get_remote_host(&promoted.host_id)
            .ok()
            .flatten()
            .unwrap_or(promoted);
        Ok(ConnectedRemoteHost { record: saved })
    }

    pub fn disconnect_remote_host(&self, host_id: &str) -> sage_core::error::AppResult<()> {
        let rh = &self.inner.remote_hosts;
        rh.connect_gate.cancel_host(host_id);
        if let Some(entry) = lock(&rh.sessions).remove(host_id) {
            let iid = entry.instance_id;
            lock(&rh.by_instance).remove(&iid);
            lock(&rh.root_paths_cache).retain(|(id, _), _| *id != iid);
            lock(&rh.repo_snapshots).retain(|(id, _), _| *id != iid);
            self.release_shared_projects(iid);
            lock(&rh.refreshing_repos).retain(|(id, _), _| *id != iid);
            self.shared_diff_cache()
                .invalidate_host(HostId::Remote(iid));
            if let Some(abort) = lock(&entry.event_bridge).take() {
                abort.abort();
            }
            self.end_session(&entry);
        }
        lock(&rh.transient).remove(host_id);
        Ok(())
    }

    pub fn disconnect_and_end_terminals(&self, host_id: &str) -> sage_core::error::AppResult<()> {
        self.disconnect_remote_host(host_id)?;
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            lock(&self.inner.remote_hosts.open_terminals).remove(&iid);
            lock(&self.inner.remote_hosts.closed_while_away).remove(&iid);
        }
        Ok(())
    }

    pub(super) fn start_session(&self, host_id: String, session: Arc<RemoteHostSession>) {
        self.start_session_at(host_id, session, Instant::now());
    }

    fn start_session_at(
        &self,
        host_id: String,
        session: Arc<RemoteHostSession>,
        connect_started_at: Instant,
    ) {
        let rh = &self.inner.remote_hosts;
        let iid = session.host_instance_id();
        let generation = rh.next_session_gen.fetch_add(1, Ordering::AcqRel);
        let event_bridge = self.bridge_session_events(iid, &session);
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            generation,
            connect_started_at,
            session,
            socks_proxy: tokio::sync::Mutex::new(None),
            dev_ports: RemoteDevPortsCache::default(),
            event_bridge: Mutex::new(Some(event_bridge)),
        });
        if let Some(old) = lock(&rh.sessions).insert(host_id, Arc::clone(&entry)) {
            self.end_session(&old);
        }
        lock(&rh.by_instance).insert(iid, Arc::clone(&entry));
        rh.session_changed.notify_waiters();
        if let Some(terminals) = lock(&rh.open_terminals).remove(&iid) {
            entry.session.take_over_terminals(terminals);
        }
        self.close_terminals_closed_while_away();
    }

    fn end_session(&self, entry: &ActiveRemoteSession) {
        entry.dev_ports.clear();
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
        let (session, _) = self
            .open_session(
                &record,
                format!("test-{}", Uuid::new_v4()),
                Arc::new(AtomicBool::new(true)),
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
