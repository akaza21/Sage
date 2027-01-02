//! Generation-scoped, single-flight remote dev-server port discovery (`#1440`).
//!
//! Owned directly by each `ActiveRemoteSession` so reconnecting or disconnecting
//! invalidates stale port lists automatically, Host A and Host B never share entries,
//! concurrent New Tab Page opens coalesce onto one `ListDevPorts` RPC, and errors are
//! never cached as empty port lists.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::ListeningPort;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use tokio::sync::watch;

use super::transport::lock;
use crate::runtime::BackendRuntime;

pub(crate) const REMOTE_DEV_PORTS_TTL: Duration = Duration::from_secs(10);

type DevPortsWatchValue = Option<Result<Vec<ListeningPort>, String>>;

#[derive(Default)]
struct DevPortsCacheInner {
    cached: Option<(Vec<ListeningPort>, Instant)>,
    in_flight: Option<watch::Receiver<DevPortsWatchValue>>,
}

#[derive(Default)]
pub(crate) struct RemoteDevPortsCache {
    inner: Mutex<DevPortsCacheInner>,
}

impl RemoteDevPortsCache {
    pub(crate) fn fresh_snapshot(&self, now: Instant) -> Option<Vec<u16>> {
        let guard = lock(&self.inner);
        let (ports, ts) = guard.cached.as_ref()?;
        if now.saturating_duration_since(*ts) >= REMOTE_DEV_PORTS_TTL {
            return None;
        }
        let mut nums: Vec<u16> = ports.iter().map(|p| p.port).collect();
        nums.sort_unstable();
        nums.dedup();
        Some(nums)
    }

    pub(crate) fn clear(&self) {
        let mut guard = lock(&self.inner);
        guard.cached = None;
        guard.in_flight = None;
    }
}

impl BackendRuntime {
    /// Returns cached remote dev-server port numbers for the active session generation if fresh.
    pub fn cached_dev_ports_for_host(&self, host_id: HostId) -> Vec<u16> {
        let HostId::Remote(iid) = host_id else {
            return crate::browser::cached_dev_servers_snapshot();
        };
        let Ok(entry) = self.active_remote_by_instance(iid) else {
            return Vec::new();
        };
        entry
            .dev_ports
            .fresh_snapshot(Instant::now())
            .unwrap_or_default()
    }

    pub async fn list_dev_ports_for_host(&self, host_id: HostId) -> AppResult<Vec<ListeningPort>> {
        self.list_dev_ports_cached_for_host(host_id, false).await
    }

    /// Discovers listening dev ports for `host_id`, sharing per-session results for up to
    /// `REMOTE_DEV_PORTS_TTL` (10 s) and coalescing concurrent callers onto a single RPC (`#1440`).
    pub async fn list_dev_ports_cached_for_host(
        &self,
        host_id: HostId,
        force: bool,
    ) -> AppResult<Vec<ListeningPort>> {
        let HostId::Remote(iid) = host_id else {
            return match self.call_host(host_id, HostRequest::ListDevPorts).await? {
                HostResponse::DevPorts(ports) => Ok(ports),
                _ => Err(AppError::InvalidRequest(
                    "unexpected dev ports response".into(),
                )),
            };
        };

        let entry = self
            .active_remote_by_instance(iid)
            .map_err(AppError::ComputerDidNotAnswer)?;

        enum Plan {
            Hit(Vec<ListeningPort>),
            Join(watch::Receiver<Option<Result<Vec<ListeningPort>, String>>>),
            Start(watch::Sender<Option<Result<Vec<ListeningPort>, String>>>),
        }

        let plan = {
            let mut guard = lock(&entry.dev_ports.inner);
            if !force
                && let Some((ports, ts)) = &guard.cached
                && ts.elapsed() < REMOTE_DEV_PORTS_TTL
            {
                Plan::Hit(ports.clone())
            } else if let Some(rx) = guard.in_flight.clone() {
                Plan::Join(rx)
            } else {
                let (tx, rx) = watch::channel(None);
                guard.in_flight = Some(rx);
                Plan::Start(tx)
            }
        };

        match plan {
            Plan::Hit(ports) => Ok(ports),
            Plan::Join(mut rx) => loop {
                if let Some(result) = rx.borrow().clone() {
                    return result.map_err(AppError::ComputerDidNotAnswer);
                }
                if rx.changed().await.is_err() {
                    return Err(AppError::ComputerDidNotAnswer(
                        super::transport::NOT_CONNECTED.to_owned(),
                    ));
                }
            },
            Plan::Start(tx) => {
                struct InFlightReset<'a> {
                    cache: &'a RemoteDevPortsCache,
                    tx: Option<watch::Sender<DevPortsWatchValue>>,
                }
                impl Drop for InFlightReset<'_> {
                    fn drop(&mut self) {
                        lock(&self.cache.inner).in_flight = None;
                        if let Some(tx) = self.tx.take() {
                            let _ = tx.send(Some(Err(super::transport::NOT_CONNECTED.to_owned())));
                        }
                    }
                }
                let mut reset = InFlightReset {
                    cache: &entry.dev_ports,
                    tx: Some(tx),
                };
                let fetched = match self.call_host(host_id, HostRequest::ListDevPorts).await {
                    Ok(HostResponse::DevPorts(ports)) => Ok(ports),
                    Ok(_) => Err(AppError::InvalidRequest(
                        "unexpected dev ports response".into(),
                    )),
                    Err(err) => Err(err),
                };
                let tx_done = reset.tx.take();
                {
                    let mut guard = lock(&entry.dev_ports.inner);
                    guard.in_flight = None;
                    if let Ok(ref ports) = fetched {
                        guard.cached = Some((ports.clone(), Instant::now()));
                    }
                }
                if let Some(tx) = tx_done {
                    let _ = tx.send(Some(fetched.as_ref().cloned().map_err(ToString::to_string)));
                }
                fetched
            }
        }
    }
}
