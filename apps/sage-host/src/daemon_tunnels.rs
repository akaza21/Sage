//! Per-connection multiplexed loopback TCP tunnels with credit-based flow control.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::frame::WireFrame;
use sage_host_protocol::rpc::HostRpcError;
use sage_host_protocol::wire_turbo::BIN_TAG_TUNNEL_DATA;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use crate::byte_queue::ByteBoundedSender;
use crate::daemon_lanes::{OutboundFrame, encode_outbound_frame, encode_stream_outbound_frame};

const MAX_CLIENT_TUNNELS: usize = 32;
const INITIAL_TUNNEL_CREDIT: u64 = 262_144;
const MAX_TUNNEL_CREDIT: u64 = 4 * 1024 * 1024;
const TUNNEL_READ_CHUNK_BYTES: usize = 16_384;
const TUNNEL_CREDIT_REPLENISH_THRESHOLD: u32 = 32_768;
const TUNNEL_CREDIT_IDLE_FLUSH: Duration = Duration::from_millis(10);
const TUNNEL_WRITE_QUEUE_CAP: usize = 64;
const TUNNEL_DIAL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct TunnelFlowStats {
    starvation_events: AtomicU64,
    credit_starvation_us: AtomicU64,
}

struct TunnelEntry {
    write_tx: mpsc::Sender<Vec<u8>>,
    credit: Arc<AtomicU64>,
    credit_notify: Arc<Notify>,
    read_abort: Option<AbortHandle>,
    write_abort: AbortHandle,
}

impl TunnelEntry {
    fn abort(&self) {
        if let Some(abort) = &self.read_abort {
            abort.abort();
        }
        self.write_abort.abort();
        self.credit_notify.notify_waiters();
    }
}

pub(crate) struct PendingTunnelRead {
    tunnels: Arc<ClientTunnels>,
    tunnel_id: u64,
    tcp_read: OwnedReadHalf,
    credit: Arc<AtomicU64>,
    credit_notify: Arc<Notify>,
    flow_stats: Arc<TunnelFlowStats>,
    open_halves: Arc<AtomicU8>,
    tunnel_data_tx: ByteBoundedSender<OutboundFrame>,
    allow_binary_streams: bool,
}

impl PendingTunnelRead {
    pub(crate) fn start(self) {
        let (tunnel_id, tunnels) = (self.tunnel_id, Arc::clone(&self.tunnels));
        let handle = tokio::spawn(pump_tcp_to_wire(self));
        if let Some(entry) = tunnels.lock_entries().get_mut(&tunnel_id) {
            entry.read_abort = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }
}

pub(crate) struct ClientTunnels {
    next_id: AtomicU64,
    entries: Mutex<HashMap<u64, TunnelEntry>>,
}

impl ClientTunnels {
    pub(crate) fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock_entries(&self) -> MutexGuard<'_, HashMap<u64, TunnelEntry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn open_tunnel(
        self: &Arc<Self>,
        target_host: &str,
        target_port: u16,
        control_tx: ByteBoundedSender<OutboundFrame>,
        tunnel_data_tx: ByteBoundedSender<OutboundFrame>,
        allow_binary_streams: bool,
    ) -> Result<(u64, PendingTunnelRead), HostRpcError> {
        let addr = validate_loopback_target(target_host, target_port)?;
        if self.lock_entries().len() >= MAX_CLIENT_TUNNELS {
            return Err(capacity_err());
        }
        let stream = tokio::time::timeout(TUNNEL_DIAL_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| HostRpcError::Timeout {
                message: format!("timed out connecting to {addr}"),
            })?
            .map_err(|err| HostRpcError::NotFound {
                message: format!("failed to connect to {addr}: {err}"),
            })?;
        let _ = stream.set_nodelay(true);
        let (tcp_read, tcp_write) = stream.into_split();
        let tunnel_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (write_tx, write_rx) = mpsc::channel::<Vec<u8>>(TUNNEL_WRITE_QUEUE_CAP);
        let credit = Arc::new(AtomicU64::new(INITIAL_TUNNEL_CREDIT));
        let credit_notify = Arc::new(Notify::new());
        let flow_stats = Arc::new(TunnelFlowStats::default());
        let open_halves = Arc::new(AtomicU8::new(2));

        let mut entries = self.lock_entries();
        if entries.len() >= MAX_CLIENT_TUNNELS {
            return Err(capacity_err());
        }
        let write_join = tokio::spawn(pump_wire_to_tcp(
            Arc::clone(self),
            tunnel_id,
            tcp_write,
            write_rx,
            Arc::clone(&open_halves),
            control_tx,
        ));
        entries.insert(
            tunnel_id,
            TunnelEntry {
                write_tx,
                credit: Arc::clone(&credit),
                credit_notify: Arc::clone(&credit_notify),
                read_abort: None,
                write_abort: write_join.abort_handle(),
            },
        );
        drop(entries);

        let pending = PendingTunnelRead {
            tunnels: Arc::clone(self),
            tunnel_id,
            tcp_read,
            credit,
            credit_notify,
            flow_stats,
            open_halves,
            tunnel_data_tx,
            allow_binary_streams,
        };
        Ok((tunnel_id, pending))
    }

    pub(crate) fn close_tunnel(&self, tunnel_id: u64) {
        if let Some(entry) = self.lock_entries().remove(&tunnel_id) {
            entry.abort();
        }
    }

    pub(crate) fn send_data(&self, tunnel_id: u64, chunk: Vec<u8>) {
        let Some(tx) = self
            .lock_entries()
            .get(&tunnel_id)
            .map(|e| e.write_tx.clone())
        else {
            return;
        };
        if tx.try_send(chunk).is_err() {
            self.close_tunnel(tunnel_id);
        }
    }

    pub(crate) fn add_credit(&self, tunnel_id: u64, add_bytes: u32) {
        let Some((credit, notify)) = self
            .lock_entries()
            .get(&tunnel_id)
            .map(|e| (Arc::clone(&e.credit), Arc::clone(&e.credit_notify)))
        else {
            return;
        };
        let add = u64::from(add_bytes);
        let _ = credit.fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            Some(cur.saturating_add(add).min(MAX_TUNNEL_CREDIT))
        });
        notify.notify_one();
    }

    pub(crate) fn close_all(&self) {
        for (_, entry) in self.lock_entries().drain() {
            entry.abort();
        }
    }

    fn finish_half(&self, tunnel_id: u64, open_halves: &AtomicU8) {
        if open_halves.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.lock_entries().remove(&tunnel_id);
        }
    }
}

fn capacity_err() -> HostRpcError {
    HostRpcError::CapacityExceeded {
        message: format!("max {MAX_CLIENT_TUNNELS} active tunnels per client exceeded"),
    }
}

fn validate_loopback_target(host: &str, port: u16) -> Result<SocketAddr, HostRpcError> {
    if port == 0 {
        return Err(HostRpcError::InvalidRequest {
            message: "tunnel target_port must be greater than zero".into(),
        });
    }
    let host = host.trim();
    if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    } else if host == "::1" {
        Ok(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))
    } else {
        Err(HostRpcError::PermissionDenied {
            message: format!("tunnel target '{host}' must be loopback"),
        })
    }
}

async fn send_encoded_on(tx: &ByteBoundedSender<OutboundFrame>, frame: WireFrame) -> bool {
    let Some(outbound) = encode_outbound_frame(frame) else {
        return true;
    };
    let len = outbound.byte_len();
    tx.send(outbound, len).await.is_ok()
}

async fn send_tunnel_data(
    tx: &ByteBoundedSender<OutboundFrame>,
    tunnel_id: u64,
    stream_seq: u64,
    chunk: Vec<u8>,
    allow_binary_streams: bool,
) -> bool {
    let Some(outbound) = encode_stream_outbound_frame(
        BIN_TAG_TUNNEL_DATA,
        tunnel_id,
        stream_seq,
        chunk,
        allow_binary_streams,
    ) else {
        return true;
    };
    let len = outbound.byte_len();
    tx.send(outbound, len).await.is_ok()
}

async fn pump_tcp_to_wire(mut p: PendingTunnelRead) {
    let mut buf = vec![0_u8; TUNNEL_READ_CHUNK_BYTES];
    let mut stream_seq = 0_u64;
    loop {
        let want = loop {
            let notified = p.credit_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let avail = p.credit.load(Ordering::Acquire);
            if avail > 0 {
                break usize::try_from(avail)
                    .unwrap_or(TUNNEL_READ_CHUNK_BYTES)
                    .min(TUNNEL_READ_CHUNK_BYTES);
            }
            let starved_at = Instant::now();
            p.flow_stats
                .starvation_events
                .fetch_add(1, Ordering::Relaxed);
            let woke = tokio::select! {
                biased;
                () = p.tunnel_data_tx.closed() => false,
                () = notified => true,
            };
            let elapsed_us = u64::try_from(starved_at.elapsed().as_micros()).unwrap_or(u64::MAX);
            p.flow_stats
                .credit_starvation_us
                .fetch_add(elapsed_us, Ordering::Relaxed);
            if !woke {
                p.tunnels.finish_half(p.tunnel_id, &p.open_halves);
                return;
            }
        };
        let read_res = tokio::select! {
            biased;
            () = p.tunnel_data_tx.closed() => break,
            res = p.tcp_read.read(&mut buf[..want]) => res,
        };
        match read_res {
            Ok(0) | Err(_) => {
                stream_seq = stream_seq.saturating_add(1);
                let _ = send_tunnel_data(
                    &p.tunnel_data_tx,
                    p.tunnel_id,
                    stream_seq,
                    Vec::new(),
                    p.allow_binary_streams,
                )
                .await;
                break;
            }
            Ok(n) => {
                let delta = u64::try_from(n).unwrap_or(u64::MAX);
                let _ = p
                    .credit
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                        Some(c.saturating_sub(delta))
                    });
                stream_seq = stream_seq.saturating_add(1);
                if !send_tunnel_data(
                    &p.tunnel_data_tx,
                    p.tunnel_id,
                    stream_seq,
                    buf[..n].to_vec(),
                    p.allow_binary_streams,
                )
                .await
                {
                    break;
                }
            }
        }
    }
    p.tunnels.finish_half(p.tunnel_id, &p.open_halves);
}

async fn pump_wire_to_tcp(
    tunnels: Arc<ClientTunnels>,
    tunnel_id: u64,
    mut tcp_write: OwnedWriteHalf,
    mut write_rx: mpsc::Receiver<Vec<u8>>,
    open_halves: Arc<AtomicU8>,
    control_tx: ByteBoundedSender<OutboundFrame>,
) {
    let mut unacked = 0_u32;
    loop {
        let next_chunk = if unacked > 0 {
            tokio::select! {
                biased;
                chunk = write_rx.recv() => chunk,
                () = tokio::time::sleep(TUNNEL_CREDIT_IDLE_FLUSH) => {
                    let frame = WireFrame::TunnelCredit {
                        tunnel_id,
                        add_bytes: unacked,
                    };
                    if !send_encoded_on(&control_tx, frame).await {
                        break;
                    }
                    unacked = 0;
                    continue;
                }
            }
        } else {
            write_rx.recv().await
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            let _ = tcp_write.shutdown().await;
            break;
        }
        if tcp_write.write_all(&chunk).await.is_err() {
            break;
        }
        unacked = unacked.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
        if unacked >= TUNNEL_CREDIT_REPLENISH_THRESHOLD {
            let frame = WireFrame::TunnelCredit {
                tunnel_id,
                add_bytes: unacked,
            };
            if !send_encoded_on(&control_tx, frame).await {
                break;
            }
            unacked = 0;
        }
    }
    tunnels.finish_half(tunnel_id, &open_halves);
}
