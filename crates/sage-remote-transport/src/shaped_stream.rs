//! Deterministic RTT and token-bucket bandwidth stream shaping for `#1384` wire benchmarks.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

const DEFAULT_SHAPED_QUEUE_BYTES: usize = 4 * 1024 * 1024;
const MIN_SHAPED_QUEUE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedLinkProfile {
    pub rtt: Duration,
    pub bandwidth_bps: Option<u64>,
    pub queue_capacity_bytes: usize,
}

impl Default for ShapedLinkProfile {
    fn default() -> Self {
        Self::local_ipc()
    }
}

impl ShapedLinkProfile {
    pub const fn local_ipc() -> Self {
        Self {
            rtt: Duration::ZERO,
            bandwidth_bps: None,
            queue_capacity_bytes: DEFAULT_SHAPED_QUEUE_BYTES,
        }
    }

    pub const fn from_rtt_and_mbps(rtt_ms: u64, mbps: u64) -> Self {
        let bandwidth_bps = if mbps == 0 {
            None
        } else {
            Some(mbps.saturating_mul(1_000_000))
        };
        Self {
            rtt: Duration::from_millis(rtt_ms),
            bandwidth_bps,
            queue_capacity_bytes: DEFAULT_SHAPED_QUEUE_BYTES,
        }
    }

    pub const fn ssh_simulated(rtt_ms: u64, mbps: u64) -> Self {
        Self::from_rtt_and_mbps(rtt_ms, mbps)
    }

    pub const fn tailscale_simulated(rtt_ms: u64, mbps: u64) -> Self {
        Self::from_rtt_and_mbps(rtt_ms, mbps)
    }

    pub const fn with_queue_capacity(mut self, bytes: usize) -> Self {
        self.queue_capacity_bytes = if bytes < MIN_SHAPED_QUEUE_BYTES {
            MIN_SHAPED_QUEUE_BYTES
        } else {
            bytes
        };
        self
    }

    pub(crate) fn one_way_delay(self) -> Duration {
        self.rtt / 2
    }

    pub(crate) fn serialization_delay(self, bytes: usize) -> Duration {
        let Some(bps) = self.bandwidth_bps else {
            return Duration::ZERO;
        };
        if bps == 0 || bytes == 0 {
            return Duration::ZERO;
        }
        // bits * 1e9 / bps = nanoseconds
        let bits = (bytes as u128).saturating_mul(8);
        let nanos = bits.saturating_mul(1_000_000_000).div_ceil(u128::from(bps));
        let capped = u64::try_from(nanos).unwrap_or(u64::MAX);
        Duration::from_nanos(capped)
    }
}

struct QueuedPacket {
    deliver_at: Instant,
    data: Vec<u8>,
    offset: usize,
}

struct ShapedPipe {
    profile: ShapedLinkProfile,
    queue: VecDeque<QueuedPacket>,
    queued_bytes: usize,
    tx_cursor: Instant,
    closed: bool,
    read_waker: Option<Waker>,
    write_waker: Option<Waker>,
}

impl ShapedPipe {
    fn new(profile: ShapedLinkProfile) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            profile,
            queue: VecDeque::new(),
            queued_bytes: 0,
            tx_cursor: Instant::now(),
            closed: false,
            read_waker: None,
            write_waker: None,
        }))
    }
}

/// Full-duplex in-memory byte stream enforcing deterministic propagation RTT and bandwidth caps.
pub struct ShapedDuplex {
    inbound: Arc<Mutex<ShapedPipe>>,
    outbound: Arc<Mutex<ShapedPipe>>,
    read_sleep: Option<Pin<Box<Sleep>>>,
}

pub fn shaped_duplex_pair(profile: ShapedLinkProfile) -> (ShapedDuplex, ShapedDuplex) {
    let a_to_b = ShapedPipe::new(profile);
    let b_to_a = ShapedPipe::new(profile);
    let a = ShapedDuplex {
        inbound: Arc::clone(&b_to_a),
        outbound: Arc::clone(&a_to_b),
        read_sleep: None,
    };
    let b = ShapedDuplex {
        inbound: a_to_b,
        outbound: b_to_a,
        read_sleep: None,
    };
    (a, b)
}

impl Drop for ShapedDuplex {
    fn drop(&mut self) {
        let mut out = self.outbound.lock().unwrap_or_else(PoisonError::into_inner);
        out.closed = true;
        if let Some(waker) = out.read_waker.take() {
            waker.wake();
        }
        drop(out);
        let mut inc = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
        inc.closed = true;
        if let Some(waker) = inc.write_waker.take() {
            waker.wake();
        }
    }
}

impl AsyncRead for ShapedDuplex {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let now = Instant::now();
            let mut pipe = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(front) = pipe.queue.front_mut() {
                if front.deliver_at <= now {
                    let avail = &front.data[front.offset..];
                    let take = avail.len().min(buf.remaining());
                    buf.put_slice(&avail[..take]);
                    front.offset += take;
                    let drained = front.offset >= front.data.len();
                    pipe.queued_bytes = pipe.queued_bytes.saturating_sub(take);
                    if drained {
                        pipe.queue.pop_front();
                    }
                    let write_waker = pipe.write_waker.take();
                    drop(pipe);
                    self.read_sleep = None;
                    if let Some(waker) = write_waker {
                        waker.wake();
                    }
                    return Poll::Ready(Ok(()));
                }
                let wake_at = front.deliver_at;
                drop(pipe);
                let sleep = self
                    .read_sleep
                    .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(wake_at)));
                sleep.as_mut().reset(wake_at);
                match sleep.as_mut().poll(cx) {
                    Poll::Ready(()) => continue,
                    Poll::Pending => return Poll::Pending,
                }
            }
            if pipe.closed {
                return Poll::Ready(Ok(()));
            }
            pipe.read_waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
    }
}

impl AsyncWrite for ShapedDuplex {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut pipe = self.outbound.lock().unwrap_or_else(PoisonError::into_inner);
        if pipe.closed {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "shaped duplex peer closed",
            )));
        }
        let cap = pipe.profile.queue_capacity_bytes;
        if pipe.queued_bytes >= cap {
            pipe.write_waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let take = buf.len().min(cap - pipe.queued_bytes);
        let now = Instant::now();
        let start_tx = if pipe.tx_cursor > now {
            pipe.tx_cursor
        } else {
            now
        };
        let finish_tx = start_tx + pipe.profile.serialization_delay(take);
        let deliver_at = finish_tx + pipe.profile.one_way_delay();
        pipe.tx_cursor = finish_tx;
        pipe.queued_bytes = pipe.queued_bytes.saturating_add(take);
        pipe.queue.push_back(QueuedPacket {
            deliver_at,
            data: buf[..take].to_vec(),
            offset: 0,
        });
        let read_waker = pipe.read_waker.take();
        drop(pipe);
        if let Some(waker) = read_waker {
            waker.wake();
        }
        Poll::Ready(Ok(take))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let mut pipe = self.outbound.lock().unwrap_or_else(PoisonError::into_inner);
        pipe.closed = true;
        let read_waker = pipe.read_waker.take();
        drop(pipe);
        if let Some(waker) = read_waker {
            waker.wake();
        }
        Poll::Ready(Ok(()))
    }
}

/// Deterministic pacing wrapper over any existing `AsyncRead + AsyncWrite` transport stream.
pub struct ShapedStream<T> {
    inner: T,
    profile: ShapedLinkProfile,
    next_write_ready: Instant,
    write_sleep: Option<Pin<Box<Sleep>>>,
}

impl<T> ShapedStream<T> {
    pub fn new(inner: T, profile: ShapedLinkProfile) -> Self {
        Self {
            inner,
            profile,
            next_write_ready: Instant::now(),
            write_sleep: None,
        }
    }

    pub fn profile(&self) -> ShapedLinkProfile {
        self.profile
    }

    pub fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for ShapedStream<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for ShapedStream<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let now = Instant::now();
        if self.next_write_ready > now {
            let until = self.next_write_ready;
            let sleep = self
                .write_sleep
                .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(until)));
            sleep.as_mut().reset(until);
            match sleep.as_mut().poll(cx) {
                Poll::Ready(()) => self.write_sleep = None,
                Poll::Pending => return Poll::Pending,
            }
        }
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = &res {
            let delay = self.profile.serialization_delay(*written) + self.profile.one_way_delay();
            if !delay.is_zero() {
                self.next_write_ready = Instant::now() + delay;
            }
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
