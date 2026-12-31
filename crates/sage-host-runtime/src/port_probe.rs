//! Bounded loopback dev-server port probe (capped at 32 ports) with
//! single-flight coalescing and short TTL caching (`#1440`).

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::event::ListeningPort;
use tokio::net::TcpStream;
use tokio::sync::watch;

pub const MAX_DEV_PORTS: usize = 32;
pub const DEFAULT_DEV_PORT_CACHE_TTL: Duration = Duration::from_secs(3);

const CANDIDATE_DEV_PORTS: [u16; MAX_DEV_PORTS] = [
    3000, 3001, 3002, 3030, 4000, 4173, 4200, 4321, 5000, 5001, 5173, 5174, 5432, 6006, 6379, 7000,
    7777, 8000, 8001, 8008, 8080, 8081, 8443, 8787, 8888, 9000, 9001, 9090, 9222, 9229, 1313, 1420,
];

struct CachedPorts {
    ports: Vec<ListeningPort>,
    probed_at: Instant,
}

#[derive(Default)]
struct ProbeFlightState {
    cached: Option<CachedPorts>,
    in_flight: Option<watch::Receiver<Option<Vec<ListeningPort>>>>,
}

/// Per-engine single-flight + short-TTL dev-server port discovery cache (`#1440`).
pub struct DevPortProbeCache {
    ttl: Mutex<Duration>,
    state: Arc<Mutex<ProbeFlightState>>,
    probe_count: AtomicU64,
}

impl Default for DevPortProbeCache {
    fn default() -> Self {
        Self::new(DEFAULT_DEV_PORT_CACHE_TTL)
    }
}

impl DevPortProbeCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl: Mutex::new(ttl),
            state: Arc::new(Mutex::new(ProbeFlightState::default())),
            probe_count: AtomicU64::new(0),
        }
    }

    pub fn set_ttl(&self, ttl: Duration) {
        *self.ttl.lock().unwrap_or_else(PoisonError::into_inner) = ttl;
    }

    pub fn invalidate(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cached = None;
    }

    pub fn probe_count(&self) -> u64 {
        self.probe_count.load(Ordering::Acquire)
    }

    pub async fn list(&self, force_fresh: bool) -> Vec<ListeningPort> {
        let ttl = *self.ttl.lock().unwrap_or_else(PoisonError::into_inner);
        let join_or_lead = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !force_fresh
                && let Some(cached) = state.cached.as_ref()
                && cached.probed_at.elapsed() < ttl
            {
                return cached.ports.clone();
            }
            if let Some(rx) = state.in_flight.clone() {
                Err(rx)
            } else {
                let (tx, rx) = watch::channel(None);
                state.in_flight = Some(rx);
                Ok(tx)
            }
        };

        match join_or_lead {
            Err(mut rx) => loop {
                if let Some(ports) = rx.borrow().clone() {
                    return ports;
                }
                if rx.changed().await.is_err() {
                    return probe_dev_ports_uncached().await;
                }
            },
            Ok(tx) => {
                struct FlightCleanup<'a> {
                    state: &'a Mutex<ProbeFlightState>,
                    tx: Option<watch::Sender<Option<Vec<ListeningPort>>>>,
                }
                impl Drop for FlightCleanup<'_> {
                    fn drop(&mut self) {
                        if let Some(tx) = self.tx.take() {
                            let mut state =
                                self.state.lock().unwrap_or_else(PoisonError::into_inner);
                            state.in_flight = None;
                            drop(tx);
                        }
                    }
                }

                let mut cleanup = FlightCleanup {
                    state: &self.state,
                    tx: Some(tx),
                };
                self.probe_count.fetch_add(1, Ordering::AcqRel);
                let ports = probe_dev_ports_uncached().await;
                let probed_at = Instant::now();
                {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if ttl > Duration::ZERO {
                        state.cached = Some(CachedPorts {
                            ports: ports.clone(),
                            probed_at,
                        });
                    }
                    state.in_flight = None;
                }
                if let Some(tx) = cleanup.tx.take() {
                    let _ = tx.send(Some(ports.clone()));
                }
                ports
            }
        }
    }
}

/// Coalesces concurrent standalone `list_dev_ports()` calls without retaining stale
/// cross-call TTL across unrelated callers or test fixtures.
pub async fn list_dev_ports() -> Vec<ListeningPort> {
    static STANDALONE_FLIGHT: OnceLock<DevPortProbeCache> = OnceLock::new();
    STANDALONE_FLIGHT
        .get_or_init(|| DevPortProbeCache::new(Duration::ZERO))
        .list(true)
        .await
}

async fn probe_dev_ports_uncached() -> Vec<ListeningPort> {
    #[cfg(target_os = "linux")]
    if let Some(ports) = probe_proc_net_tcp() {
        return ports;
    }

    let mut set = tokio::task::JoinSet::new();
    for port in CANDIDATE_DEV_PORTS {
        set.spawn(async move {
            let addr: SocketAddr = ([127, 0, 0, 1], port).into();
            let res =
                tokio::time::timeout(Duration::from_millis(45), TcpStream::connect(addr)).await;
            matches!(res, Ok(Ok(_))).then_some(port)
        });
    }
    let mut found = BTreeSet::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Some(port)) = res {
            found.insert(port);
        }
    }
    found
        .into_iter()
        .take(MAX_DEV_PORTS)
        .map(|port| ListeningPort {
            port,
            addr: format!("127.0.0.1:{port}"),
            pid: None,
            process_name: None,
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn probe_proc_net_tcp() -> Option<Vec<ListeningPort>> {
    let mut found = BTreeSet::new();
    let v4 = std::fs::read_to_string("/proc/net/tcp").ok()?;
    collect_proc_ports(&v4, false, &mut found);
    if let Ok(v6) = std::fs::read_to_string("/proc/net/tcp6") {
        collect_proc_ports(&v6, true, &mut found);
    }
    Some(
        found
            .into_iter()
            .take(MAX_DEV_PORTS)
            .map(|(port, is_v6)| ListeningPort {
                port,
                addr: if is_v6 {
                    format!("[::1]:{port}")
                } else {
                    format!("127.0.0.1:{port}")
                },
                pid: None,
                process_name: None,
            })
            .collect(),
    )
}

#[cfg(target_os = "linux")]
fn collect_proc_ports(contents: &str, is_v6: bool, out: &mut BTreeSet<(u16, bool)>) {
    for line in contents.lines().skip(1) {
        if out.len() >= MAX_DEV_PORTS {
            break;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || cols[3] != "0A" {
            continue;
        }
        let Some((ip_hex, port_hex)) = cols[1].split_once(':') else {
            continue;
        };
        let is_loopback = if is_v6 {
            ip_hex == "00000000000000000000000001000000"
        } else {
            ip_hex == "0100007F"
        };
        if !is_loopback {
            continue;
        }
        if let Ok(port) = u16::from_str_radix(port_hex, 16)
            && port > 0
        {
            out.insert((port, is_v6));
        }
    }
}
