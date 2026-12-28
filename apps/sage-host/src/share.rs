//! Lets other computers use the Sage that already runs here as a desktop app.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_runtime::local_engine::LocalHostEngine;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::daemon::{
    ORPHAN_PTY_GRACE, REAP_EVERY, accept_clients, last_tailscale_addr, spawn_event_pump,
    write_tailscale_addr_file,
};
use crate::daemon_queue::DaemonState;
use crate::device_access::end_terminals_of_forgotten;
use crate::ipc::{LocalListener, cleanup_listener_endpoint};
use crate::load_watch::watch_load;
use crate::pair::discard_pairing_codes;
use crate::tailscale_listener::TailscaleLoopbackListener;

pub struct SharedComputer {
    state: Arc<DaemonState>,
    local_addr: SocketAddr,
    last_addr: Option<SocketAddr>,
    event_pump: JoinHandle<()>,
    load_watch: JoinHandle<()>,
    terminal_reaper: JoinHandle<()>,
    accepting: Mutex<Option<JoinHandle<()>>>,
}

impl SharedComputer {
    /// Serves `engine` to SSH helpers of this user and on a loopback port for `tailscale serve`.
    /// It keeps the port of the last time, so that an old route never points at another program.
    pub async fn start(engine: Arc<LocalHostEngine>) -> std::io::Result<Self> {
        let profile_dir = engine.profile_dir().to_owned();
        let mut local = LocalListener::bind(&profile_dir).map_err(std::io::Error::other)?;
        let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let last_addr = last_tailscale_addr(&profile_dir);
        let ts_listener = match TailscaleLoopbackListener::bind(last_addr.unwrap_or(any_port)).await
        {
            Ok(listener) => listener,
            Err(_) => TailscaleLoopbackListener::bind(any_port).await?,
        };
        let local_addr = ts_listener.local_addr();
        write_tailscale_addr_file(&profile_dir, local_addr);
        let state = DaemonState::new(engine, true);
        let event_pump = spawn_event_pump(&state);
        let load_watch = tokio::spawn(watch_load(Arc::clone(&state)));
        let terminal_reaper = tokio::spawn({
            let state = Arc::clone(&state);
            async move {
                loop {
                    tokio::time::sleep(REAP_EVERY).await;
                    end_terminals_of_forgotten(&state);
                    state.engine.reap_orphaned_terminals(ORPHAN_PTY_GRACE);
                }
            }
        });
        let accepting = tokio::spawn({
            let state = Arc::clone(&state);
            async move { accept_clients(&state, &mut local, Some(&ts_listener)).await }
        });
        Ok(Self {
            state,
            local_addr,
            last_addr,
            event_pump,
            load_watch,
            terminal_reaper,
            accepting: Mutex::new(Some(accepting)),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }

    /// The port that an address left over from an earlier start of Sage points to.
    pub fn last_local_port(&self) -> Option<u16> {
        self.last_addr.map(|addr| addr.port())
    }

    pub fn device_changes(&self) -> watch::Receiver<()> {
        self.state.pairings_changed.subscribe()
    }

    /// Ends the connections and terminals of devices that are no longer paired.
    pub fn devices_changed(&self) {
        self.state.pairings_changed.send_replace(());
        end_terminals_of_forgotten(&self.state);
    }

    /// Ends the connections of paired devices, and leaves those of SSH helpers alone.
    pub fn disconnect_devices(&self) {
        self.state.address_withdrawn.send_replace(());
    }

    /// Ends every connection and the terminals opened over them, and frees the port and the socket.
    pub async fn stop(&self) {
        self.state.shutdown_tx.send_replace(true);
        self.event_pump.abort();
        self.load_watch.abort();
        self.terminal_reaper.abort();
        let accepting = lock(&self.accepting).take();
        if let Some(accepting) = accepting {
            let _ = accepting.await;
        }
        self.state.engine.close_all_remote_terminals();
        let _ = discard_pairing_codes(self.profile_dir());
        cleanup_listener_endpoint(self.profile_dir());
    }

    fn profile_dir(&self) -> &Path {
        self.state.engine.profile_dir()
    }
}
