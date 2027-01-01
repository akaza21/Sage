//! Headless `sage-host --daemon` server and idle-exit supervisor.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::id::RemoteServerKind;
use sage_host_runtime::HostRunMode;
use sage_host_runtime::local_engine::LocalHostEngine;
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};

use crate::daemon_client::handle_client;
use crate::daemon_queue::DaemonState;
use crate::device_access::end_terminals_of_forgotten;
use crate::ipc::{LocalListener, cleanup_listener_endpoint};
use crate::load_watch::watch_load;
use crate::lock::{DaemonLock, LockError};
use crate::tailscale_listener::TailscaleLoopbackListener;

pub(crate) const REAP_EVERY: Duration = Duration::from_secs(5);
pub(crate) const ORPHAN_PTY_GRACE: Duration = Duration::from_secs(300);
const CLIENTS_END_LIMIT: Duration = Duration::from_secs(2);
const DAEMON_DB_SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub profile_dir: PathBuf,
    pub idle_exit_secs: u64,
    pub started_by_us: bool,
    pub server_kind: RemoteServerKind,
    pub tailscale_loopback: Option<SocketAddr>,
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("lock error: {0}")]
    Lock(#[from] LockError),
    #[error("IPC error: {0}")]
    Ipc(#[from] crate::ipc::IpcError),
    #[error("runtime error: {0}")]
    Runtime(#[from] sage_core::error::AppError),
}

pub async fn run_daemon(config: DaemonConfig) -> Result<(), DaemonError> {
    let _lock = DaemonLock::acquire(&config.profile_dir)?;
    let mut listener = LocalListener::bind(&config.profile_dir)?;
    let ts_listener = match config.tailscale_loopback {
        Some(addr) => {
            let bound = TailscaleLoopbackListener::bind(addr)
                .await
                .map_err(crate::ipc::IpcError::Io)?;
            write_tailscale_addr_file(&config.profile_dir, bound.local_addr());
            Some(bound)
        }
        None => None,
    };
    let engine = Arc::new(LocalHostEngine::open_in(
        config.profile_dir.clone(),
        HostRunMode::Daemon {
            idle_exit_secs: config.idle_exit_secs,
            started_by_us: config.started_by_us,
            server_kind: config.server_kind,
        },
    )?);
    engine.spawn_deferred_startup_maintenance();

    let state = DaemonState::new(Arc::clone(&engine), false);
    let event_pump = spawn_event_pump(&state);
    let load_watch = tokio::spawn(watch_load(Arc::clone(&state)));

    let supervisor = tokio::spawn({
        let state = Arc::clone(&state);
        let idle_exit_secs = config.idle_exit_secs;
        async move {
            let tick_dur = if idle_exit_secs > 0 && idle_exit_secs < 5 {
                Duration::from_millis(200)
            } else {
                REAP_EVERY
            };
            let mut tick = tokio::time::interval(tick_dur);
            tick.tick().await;
            let mut idle_since: Option<Instant> = None;
            loop {
                tick.tick().await;
                end_terminals_of_forgotten(&state);
                let reaped = state.engine.reap_orphaned_terminals(ORPHAN_PTY_GRACE);
                if reaped > 0 {
                    tracing::info!(reaped, "closed orphaned remote terminal session(s)");
                }
                if idle_exit_secs == 0 {
                    continue;
                }
                if state.has_activity() {
                    idle_since = None;
                    continue;
                }
                let start = *idle_since.get_or_insert_with(Instant::now);
                if start.elapsed() >= Duration::from_secs(idle_exit_secs) {
                    if !state.try_begin_shutdown(false, 0) {
                        idle_since = None;
                        continue;
                    }
                    tracing::info!(idle_exit_secs, "idle supervisor triggering shutdown");
                    state.engine.emit(HostEvent::HostShuttingDown {
                        reason: "idleTimeout".into(),
                    });
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    let _ = state.shutdown_tx.send(true);
                    break;
                }
            }
        }
    });

    accept_clients(&state, &mut listener, ts_listener.as_ref()).await;

    supervisor.abort();
    event_pump.abort();
    load_watch.abort();
    drop(listener);
    drop(ts_listener);
    cleanup_tailscale_addr_file(&config.profile_dir);
    cleanup_listener_endpoint(&config.profile_dir);
    let shutdown_budget = sage_acp_core::close_budget().saturating_add(DAEMON_DB_SHUTDOWN_BUDGET);
    let eng = Arc::clone(&engine);
    if let Ok(report) =
        tokio::task::spawn_blocking(move || eng.shutdown_blocking_within(shutdown_budget)).await
        && report.timed_out
    {
        tracing::warn!(
            budget_ms = shutdown_budget.as_millis(),
            "daemon bounded shutdown exceeded budget"
        );
    }
    Ok(())
}

pub(crate) fn spawn_event_pump(state: &Arc<DaemonState>) -> JoinHandle<()> {
    let mut rx = state.engine.subscribe();
    let state = Arc::clone(state);
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(seq_ev) => dispatch_sequenced_event(&state, seq_ev),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let synth = SequencedHostEvent {
                        event_log_id: state.engine.event_log_id(),
                        seq: state.engine.event_seq(),
                        event: HostEvent::Resync,
                    };
                    dispatch_sequenced_event(&state, synth);
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

/// Serves clients until the shutdown, and returns when their connections have ended too.
pub(crate) async fn accept_clients(
    state: &Arc<DaemonState>,
    local: &mut LocalListener,
    ts_listener: Option<&TailscaleLoopbackListener>,
) {
    let tailscale_serve = ts_listener.is_some();
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let mut clients = JoinSet::new();
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            Some(_) = clients.join_next() => {}
            accepted = local.accept() => {
                match accepted {
                    Ok(stream) => {
                        if let Some(guard) = state.try_begin_handshake() {
                            let state = Arc::clone(state);
                            clients.spawn(handle_client(state, stream, tailscale_serve, guard));
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "daemon accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
            ts_accepted = accept_optional_ts(ts_listener) => {
                match ts_accepted {
                    Ok(stream) => {
                        if let Some(ts) = ts_listener
                            && let Some(guard) = state.try_begin_handshake()
                        {
                            clients.spawn(ts.serve(stream, Arc::clone(state), guard));
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "tailscale loopback accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
    let ending = async { while clients.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(CLIENTS_END_LIMIT, ending).await;
}

async fn accept_optional_ts(
    listener: Option<&TailscaleLoopbackListener>,
) -> std::io::Result<tokio::net::TcpStream> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

fn tailscale_addr_file(profile_dir: &Path) -> PathBuf {
    profile_dir.join("run").join("tailscale-loopback.addr")
}

pub(crate) fn write_tailscale_addr_file(profile_dir: &Path, addr: SocketAddr) {
    let _ = std::fs::write(tailscale_addr_file(profile_dir), addr.to_string());
}

pub(crate) fn last_tailscale_addr(profile_dir: &Path) -> Option<SocketAddr> {
    let written = std::fs::read_to_string(tailscale_addr_file(profile_dir)).ok()?;
    written.trim().parse().ok()
}

fn cleanup_tailscale_addr_file(profile_dir: &Path) {
    let _ = std::fs::remove_file(tailscale_addr_file(profile_dir));
}

fn dispatch_sequenced_event(state: &DaemonState, seq_ev: SequencedHostEvent) {
    // Browser MCP commands target a single owning desktop client and must never be
    // broadcast or replayed to other connected clients.
    if let HostEvent::BrowserMcpCommand { ref owner, .. } = seq_ev.event {
        let clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = clients.get(&owner.client_id) {
            client
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(seq_ev);
            client.event_notify.notify_one();
        }
        return;
    }
    // Streaming text deltas are ephemeral (`seq = 0`), never enter `EventRingBuffer`,
    // and deliver strictly to delta-capable clients currently showing `chat_id`.
    if let HostEvent::ChatStreamDelta(ref delta) = seq_ev.event {
        if delta.delta_text.is_empty()
            || delta.delta_text.len() > sage_host_protocol::event::MAX_STREAM_DELTA_BYTES
        {
            return;
        }
        let clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
        for client in clients.values() {
            if client.supports_stream_delta && client.shows_chat(&delta.chat_id) {
                client
                    .events
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(seq_ev.clone());
                client.event_notify.notify_one();
            }
        }
        return;
    }
    let mut ring = state.ring.lock().unwrap_or_else(PoisonError::into_inner);
    ring.push(seq_ev.clone());
    let clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
    let mut legacy_proj: Option<SequencedHostEvent> = None;
    for client in clients.values() {
        let outgoing = if !client.supports_stream_delta
            && matches!(seq_ev.event, HostEvent::ProjectionChanged { .. })
        {
            legacy_proj
                .get_or_insert_with(|| strip_projection_delta_fields(&seq_ev))
                .clone()
        } else {
            seq_ev.clone()
        };
        client
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(outgoing);
        client.event_notify.notify_one();
    }
    drop(clients);
    drop(ring);
}

fn strip_projection_delta_fields(seq_ev: &SequencedHostEvent) -> SequencedHostEvent {
    match &seq_ev.event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
            ..
        } => SequencedHostEvent {
            event_log_id: seq_ev.event_log_id,
            seq: seq_ev.seq,
            event: HostEvent::projection_changed(project_id.clone(), chat_id.clone()),
        },
        _ => seq_ev.clone(),
    }
}
