//! Fixed local SOCKS5 proxy bound on `127.0.0.1:0` with fail-closed OS-user
//! verification, loopback-only target routing (`localhost`/`127.0.0.1`/`[::1]`),
//! distinct target-port cap (`8`), total socket cap (`64`), and bounded clean
//! shutdown teardown (`#1437`, `#1443`).

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

use crate::TransportError;
use crate::socket_owner::verify_local_socket_owner;
use crate::socks_protocol::{SocksRoute, SystemDirectDialer, read_socks5_route, write_socks_reply};

pub use crate::socks_protocol::{
    BoxedTunnelStream, DirectPublicDialer, DirectTarget, TunnelStream, is_allowed_socks_target_host,
};

pub const MAX_PREVIEW_TARGETS: usize = 8;
pub const MAX_SOCKS_TARGETS: usize = MAX_PREVIEW_TARGETS;
pub const MAX_SOCKS_CONNECTIONS: usize = 64;

pub trait LoopbackTunnelDialer: Send + Sync + 'static {
    fn dial_loopback(
        &self,
        target_port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>>;
}

#[derive(Default)]
struct ActiveTargets {
    by_port: HashMap<u16, usize>,
    total_sockets: usize,
}

struct ActiveTargetGuard {
    state: Arc<Mutex<ActiveTargets>>,
    target_port: u16,
}

impl ActiveTargetGuard {
    fn try_acquire(state: &Arc<Mutex<ActiveTargets>>, target_port: u16) -> Option<Self> {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.total_sockets >= MAX_SOCKS_CONNECTIONS {
            return None;
        }
        if !guard.by_port.contains_key(&target_port) && guard.by_port.len() >= MAX_PREVIEW_TARGETS {
            return None;
        }
        *guard.by_port.entry(target_port).or_insert(0) += 1;
        guard.total_sockets += 1;
        Some(Self {
            state: Arc::clone(state),
            target_port,
        })
    }
}

impl Drop for ActiveTargetGuard {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.total_sockets = guard.total_sockets.saturating_sub(1);
        if let Some(count) = guard.by_port.get_mut(&self.target_port) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                guard.by_port.remove(&self.target_port);
            }
        }
    }
}

pub type SocksPreviewProxy = LocalSocks5Proxy;

pub struct LocalSocks5Proxy {
    addr: SocketAddr,
    active_targets: Arc<Mutex<ActiveTargets>>,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl LocalSocks5Proxy {
    pub async fn bind(dialer: Arc<dyn LoopbackTunnelDialer>) -> Result<Self, TransportError> {
        Self::bind_with_direct_dialer(dialer, Arc::new(SystemDirectDialer)).await
    }

    pub async fn bind_with_direct_dialer(
        dialer: Arc<dyn LoopbackTunnelDialer>,
        direct_dialer: Arc<dyn DirectPublicDialer>,
    ) -> Result<Self, TransportError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let active_targets = Arc::new(Mutex::new(ActiveTargets::default()));
        let active_c = Arc::clone(&active_targets);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_c = Arc::clone(&shutdown);
        let shutdown_notify = Arc::new(Notify::new());
        let notify_c = Arc::clone(&shutdown_notify);

        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                let notified = notify_c.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if shutdown_c.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    biased;
                    () = &mut notified => break,
                    res = listener.accept() => {
                        let (stream, peer) = match res {
                            Ok(pair) => pair,
                            Err(_) => {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        };
                        let ctx = ClientCtx {
                            local_port: addr.port(),
                            dialer: Arc::clone(&dialer),
                            direct_dialer: Arc::clone(&direct_dialer),
                            active_targets: Arc::clone(&active_c),
                            shutdown: Arc::clone(&shutdown_c),
                            shutdown_notify: Arc::clone(&notify_c),
                        };
                        connections.spawn(async move {
                            let _ = handle_socks_client(stream, peer, ctx).await;
                        });
                    }
                    Some(_) = connections.join_next(), if !connections.is_empty() => {}
                }
            }
            drop(listener);
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        });

        Ok(Self {
            addr,
            active_targets,
            shutdown,
            shutdown_notify,
            task: Mutex::new(Some(task)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_closed(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    /// Signals immediate shutdown and aborts the proxy accept loop (idempotent).
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_notify.notify_waiters();
        if let Some(handle) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }

    /// Signals shutdown and awaits bounded teardown of the listener and all active SOCKS5 tasks.
    /// Returns `true` if all tasks drained cleanly within `budget`.
    pub async fn shutdown_within(&self, budget: Duration) -> bool {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_notify.notify_waiters();
        let Some(mut handle) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return true;
        };
        if tokio::time::timeout(budget, &mut handle).await.is_ok() {
            return true;
        }
        handle.abort();
        let _ = handle.await;
        false
    }

    /// Number of distinct remote preview target ports currently active.
    pub fn active_count(&self) -> usize {
        self.active_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_port
            .len()
    }

    /// Total concurrent SOCKS5 client connections currently active.
    pub fn active_connections(&self) -> usize {
        self.active_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_sockets
    }
}

impl Drop for LocalSocks5Proxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ClientCtx {
    local_port: u16,
    dialer: Arc<dyn LoopbackTunnelDialer>,
    direct_dialer: Arc<dyn DirectPublicDialer>,
    active_targets: Arc<Mutex<ActiveTargets>>,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
}

async fn handle_socks_client(
    mut client: TcpStream,
    peer_addr: SocketAddr,
    ctx: ClientCtx,
) -> Result<(), ()> {
    if ctx.shutdown.load(Ordering::Acquire)
        || peer_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST)
        || !verify_local_socket_owner(peer_addr.port(), ctx.local_port)
    {
        return Err(());
    }
    let (route, target_port) = read_socks5_route(&mut client).await?;
    let (mut upstream, _guard) = match route {
        SocksRoute::Blocked => {
            let _ = write_socks_reply(&mut client, 0x02, 0).await;
            return Err(());
        }
        SocksRoute::RemoteLoopback(port) => {
            let Some(guard) = ActiveTargetGuard::try_acquire(&ctx.active_targets, port) else {
                let _ = write_socks_reply(&mut client, 0x01, 0).await;
                return Err(());
            };
            let Ok(stream) = ctx.dialer.dial_loopback(port).await else {
                let _ = write_socks_reply(&mut client, 0x05, 0).await;
                return Err(());
            };
            (stream, Some(guard))
        }
        SocksRoute::Direct(target) => {
            let Ok(stream) = ctx.direct_dialer.dial_public(target).await else {
                let _ = write_socks_reply(&mut client, 0x05, 0).await;
                return Err(());
            };
            (stream, None)
        }
    };

    write_socks_reply(&mut client, 0x00, target_port)
        .await
        .map_err(|_| ())?;
    let notified = ctx.shutdown_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if ctx.shutdown.load(Ordering::Acquire) {
        return Ok(());
    }
    tokio::select! {
        biased;
        () = &mut notified => {}
        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
    }
    Ok(())
}
