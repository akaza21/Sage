use std::collections::HashMap;
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use sage_core::sync::lock;

const WAKE_CONNECT_TIMEOUT: Duration = Duration::from_millis(50);

static ACTIVE_MCP_LISTENERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_MCP_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

/// Lightweight read-only snapshot of active loopback MCP transport resources.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpTransportStats {
    pub active_listeners: usize,
    pub active_connections: usize,
}

pub fn mcp_transport_stats() -> McpTransportStats {
    McpTransportStats {
        active_listeners: ACTIVE_MCP_LISTENERS.load(Ordering::Acquire),
        active_connections: ACTIVE_MCP_CONNECTIONS.load(Ordering::Acquire),
    }
}

pub(super) struct ActiveListenerGuard;

impl ActiveListenerGuard {
    pub(super) fn acquire() -> Self {
        ACTIVE_MCP_LISTENERS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for ActiveListenerGuard {
    fn drop(&mut self) {
        ACTIVE_MCP_LISTENERS.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) struct ActiveConnectionGuard {
    active: Arc<AtomicUsize>,
    conn_id: u64,
    stop_state: Arc<Mutex<StopState>>,
}

impl ActiveConnectionGuard {
    pub(super) fn try_acquire(
        active: &Arc<AtomicUsize>,
        max: usize,
        conn_id: u64,
        stop_state: Arc<Mutex<StopState>>,
    ) -> Option<Self> {
        let mut cur = active.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return None;
            }
            match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    ACTIVE_MCP_CONNECTIONS.fetch_add(1, Ordering::AcqRel);
                    return Some(Self {
                        active: Arc::clone(active),
                        conn_id,
                        stop_state,
                    });
                }
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        lock(&self.stop_state).streams.remove(&self.conn_id);
        ACTIVE_MCP_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
pub(super) struct StopState {
    pub(super) stopped: bool,
    pub(super) serve_started: bool,
    pub(super) serve_exited: bool,
    pub(super) streams: HashMap<u64, TcpStream>,
    pub(super) threads: Vec<std::thread::JoinHandle<()>>,
}

#[derive(Clone)]
pub(crate) struct LoopbackMcpStopHandle {
    sock_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    on_stop: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(super) state: Arc<Mutex<StopState>>,
    exited_cv: Arc<Condvar>,
}

impl LoopbackMcpStopHandle {
    pub(super) fn new(
        sock_addr: SocketAddr,
        stop: Arc<AtomicBool>,
        on_stop: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            sock_addr,
            stop,
            on_stop,
            state: Arc::new(Mutex::new(StopState::default())),
            exited_cv: Arc::new(Condvar::new()),
        }
    }

    pub(crate) fn stop_flag(&self) -> &Arc<AtomicBool> {
        &self.stop
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn mark_spawned(&self) {
        lock(&self.state).serve_started = true;
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(cb) = &self.on_stop {
            cb();
        }
        let streams: Vec<TcpStream> = {
            let mut state = lock(&self.state);
            state.stopped = true;
            state.streams.drain().map(|(_, stream)| stream).collect()
        };
        for stream in streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let _ = TcpStream::connect_timeout(&self.sock_addr, WAKE_CONNECT_TIMEOUT);
    }

    pub(crate) fn wait_stopped(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.state);
        while state.serve_started && !state.serve_exited {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = self
                .exited_cv
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if result.timed_out() {
                return !state.serve_started || state.serve_exited;
            }
        }
        true
    }

    fn drain_connections_and_mark_exited(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(cb) = &self.on_stop {
            cb();
        }
        let (streams, threads) = {
            let mut state = lock(&self.state);
            state.stopped = true;
            let streams: Vec<_> = state.streams.drain().map(|(_, s)| s).collect();
            let threads = std::mem::take(&mut state.threads);
            (streams, threads)
        };
        for stream in streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
        for handle in threads {
            let _ = handle.join();
        }
        let mut state = lock(&self.state);
        state.serve_exited = true;
        self.exited_cv.notify_all();
    }
}

pub(super) struct ServeExitGuard {
    pub(super) handle: LoopbackMcpStopHandle,
}

impl Drop for ServeExitGuard {
    fn drop(&mut self) {
        self.handle.drain_connections_and_mark_exited();
    }
}

pub(super) fn take_finished_threads(
    threads: &mut Vec<std::thread::JoinHandle<()>>,
) -> Vec<std::thread::JoinHandle<()>> {
    let mut finished = Vec::new();
    let mut index = 0;
    while index < threads.len() {
        if threads[index].is_finished() {
            finished.push(threads.swap_remove(index));
        } else {
            index += 1;
        }
    }
    finished
}
