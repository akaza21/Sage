//! Lets other computers use the Sage that already runs here as a desktop app.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_runtime::local_engine::LocalHostEngine;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::daemon::{
    accept_clients, last_tailscale_addr, spawn_event_pump, write_tailscale_addr_file,
};
use crate::daemon_queue::DaemonState;
use crate::ipc::{LocalListener, cleanup_listener_endpoint};
use crate::pair::{PairError, forget_paired_device};
use crate::tailscale_listener::TailscaleLoopbackListener;

pub struct SharedComputer {
    state: Arc<DaemonState>,
    local_addr: SocketAddr,
    event_pump: JoinHandle<()>,
    accepting: Mutex<Option<JoinHandle<()>>>,
}

impl SharedComputer {
    /// Serves `engine` to SSH helpers of this user and on a loopback port for `tailscale serve`.
    /// It keeps the port of the last time, so that an old route never points at another program.
    pub async fn start(engine: Arc<LocalHostEngine>) -> std::io::Result<Self> {
        let profile_dir = engine.profile_dir().to_owned();
        let mut local = LocalListener::bind(&profile_dir).map_err(std::io::Error::other)?;
        let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let last_addr = last_tailscale_addr(&profile_dir).unwrap_or(any_port);
        let ts_listener = match TailscaleLoopbackListener::bind(last_addr).await {
            Ok(listener) => listener,
            Err(_) => TailscaleLoopbackListener::bind(any_port).await?,
        };
        let local_addr = ts_listener.local_addr();
        write_tailscale_addr_file(&profile_dir, local_addr);
        let state = DaemonState::new(engine, true);
        let event_pump = spawn_event_pump(&state);
        let accepting = tokio::spawn({
            let state = Arc::clone(&state);
            async move { accept_clients(&state, &mut local, Some(&ts_listener)).await }
        });
        Ok(Self {
            state,
            local_addr,
            event_pump,
            accepting: Mutex::new(Some(accepting)),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }

    pub fn device_changes(&self) -> watch::Receiver<()> {
        self.state.pairings_changed.subscribe()
    }

    pub fn forget_device(&self, token_sha256: &str) -> Result<(), PairError> {
        forget_paired_device(self.profile_dir(), token_sha256)?;
        self.state.pairings_changed.send_replace(());
        Ok(())
    }

    /// Ends every connection and frees the port and the socket.
    pub async fn stop(&self) {
        self.state.shutdown_tx.send_replace(true);
        self.event_pump.abort();
        let accepting = lock(&self.accepting).take();
        if let Some(accepting) = accepting {
            let _ = accepting.await;
        }
        cleanup_listener_endpoint(self.profile_dir());
    }

    fn profile_dir(&self) -> &Path {
        self.state.engine.profile_dir()
    }
}
