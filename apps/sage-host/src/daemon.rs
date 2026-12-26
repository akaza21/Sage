//! Headless `sage-host --daemon` server and idle-exit supervisor.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::id::RemoteServerKind;
use sage_host_runtime::HostRunMode;
use sage_host_runtime::local_engine::LocalHostEngine;
use tokio::sync::{broadcast, watch};

use crate::daemon_client::handle_client;
use crate::daemon_queue::{DaemonState, EventRingBuffer};
use crate::ipc::{LocalListener, cleanup_listener_endpoint};
use crate::lock::{DaemonLock, LockError};

#[path = "tailscale_listener.rs"]
mod tailscale_listener;

use tailscale_listener::TailscaleLoopbackListener;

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
    let tailscale_serve = ts_listener.is_some();
    let engine = Arc::new(LocalHostEngine::open_in(
        config.profile_dir.clone(),
        HostRunMode::Daemon {
            idle_exit_secs: config.idle_exit_secs,
            started_by_us: config.started_by_us,
            server_kind: config.server_kind,
        },
    )?);

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let state = Arc::new(DaemonState {
        engine: Arc::clone(&engine),
        clients: Mutex::new(HashMap::new()),
        ring: Mutex::new(EventRingBuffer::default()),
        active_remote_children: AtomicU32::new(0),
        shutdown_tx,
    });

    let event_pump = tokio::spawn({
        let state = Arc::clone(&state);
        let mut rx = engine.subscribe();
        async move {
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
        }
    });

    let supervisor = tokio::spawn({
        let state = Arc::clone(&state);
        let idle_exit_secs = config.idle_exit_secs;
        async move {
            let tick_dur = if idle_exit_secs > 0 && idle_exit_secs < 5 {
                Duration::from_millis(200)
            } else {
                Duration::from_secs(5)
            };
            let mut tick = tokio::time::interval(tick_dur);
            tick.tick().await;
            let mut idle_since: Option<Instant> = None;
            loop {
                tick.tick().await;
                let clients = state.connected_client_count();
                let turns = state.engine.active_turn_count();
                let ptys = state.engine.active_pty_count();
                let children = state
                    .active_remote_children
                    .load(std::sync::atomic::Ordering::Acquire);
                let active = clients > 0 || turns > 0 || ptys > 0 || children > 0;
                tracing::debug!(
                    clients,
                    turns,
                    ptys,
                    children,
                    active,
                    idle_exit_secs,
                    "idle supervisor tick"
                );
                if active {
                    idle_since = None;
                    continue;
                }
                if idle_exit_secs == 0 {
                    continue;
                }
                let start = *idle_since.get_or_insert_with(Instant::now);
                let elapsed = start.elapsed();
                if elapsed >= Duration::from_secs(idle_exit_secs) {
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
            accepted = listener.accept() => {
                match accepted {
                    Ok(stream) => {
                        let state = Arc::clone(&state);
                        tokio::spawn(async move {
                            handle_client(state, stream, tailscale_serve).await;
                        });
                    }
                    Err(err) => {
                        tracing::warn!(%err, "daemon accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
            ts_accepted = accept_optional_ts(ts_listener.as_ref()) => {
                match ts_accepted {
                    Ok(stream) => {
                        if let Some(ts) = ts_listener.as_ref() {
                            ts.spawn_connection(stream, Arc::clone(&state));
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

    supervisor.abort();
    event_pump.abort();
    drop(listener);
    drop(ts_listener);
    cleanup_tailscale_addr_file(&config.profile_dir);
    cleanup_listener_endpoint(&config.profile_dir);
    let eng = Arc::clone(&engine);
    let _ = tokio::task::spawn_blocking(move || eng.shutdown_blocking()).await;
    Ok(())
}

async fn accept_optional_ts(
    listener: Option<&TailscaleLoopbackListener>,
) -> std::io::Result<tokio::net::TcpStream> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

fn write_tailscale_addr_file(profile_dir: &std::path::Path, addr: SocketAddr) {
    let path = profile_dir.join("run").join("tailscale-loopback.addr");
    let _ = std::fs::write(path, addr.to_string());
}

fn cleanup_tailscale_addr_file(profile_dir: &std::path::Path) {
    let path = profile_dir.join("run").join("tailscale-loopback.addr");
    let _ = std::fs::remove_file(path);
}

fn dispatch_sequenced_event(state: &DaemonState, seq_ev: SequencedHostEvent) {
    state
        .ring
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(seq_ev.clone());
    let clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
    for client in clients.values() {
        client
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(seq_ev.clone());
        client.event_notify.notify_one();
    }
}
