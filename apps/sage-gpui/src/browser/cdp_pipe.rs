//! Multiplexed NUL-delimited JSON-over-pipe Chrome DevTools Protocol (CDP) transport (`W1`).
//!
//! Replaces loopback TCP/WebSocket CDP completely: Chromium receives anonymous OS pipes on
//! fd 3/4 via `--remote-debugging-pipe`, so no listening TCP port or `DevToolsActivePort` file
//! is ever created and no other same-user process can attach.
//!
//! One dedicated reader thread dispatches:
//! - command responses directly by `"id"` (never blocked or failed by queued events);
//! - per-tab `"sessionId"` events into a bounded ring (`MAX_SESSION_EVENTS = 128`, dropping
//!   oldest on overflow so frozen/hidden tabs never build an unbounded queue — `W3`);
//! - browser-level events (no `"sessionId"`) to a single host-level handler.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, compiler_fence};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(super) enum CdpError {
    Transport(String),
    Command(String),
}

impl CdpError {
    pub(super) fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Transport(msg) | Self::Command(msg) => msg,
        }
    }
}

const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_SESSION_EVENTS: usize = 128;

type PendingMap = HashMap<u64, mpsc::SyncSender<Result<Value, CdpError>>>;
type BrowserEventHandler = Box<dyn FnMut(Value) + Send>;
type SessionInterceptor = Arc<dyn Fn(&Value) -> Option<(&'static str, Value)> + Send + Sync>;

#[derive(Default)]
struct SessionQueue {
    events: VecDeque<Value>,
    closed: bool,
    interceptor: Option<SessionInterceptor>,
}

#[derive(Default)]
struct SessionSlot {
    queue: Mutex<SessionQueue>,
    cv: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl SessionSlot {
    fn push(&self, msg: Value) {
        let mut q = lock(&self.queue);
        if q.closed {
            return;
        }
        if q.events.len() >= MAX_SESSION_EVENTS {
            // P3-6: evict oldest low-priority event before dropping control events.
            if let Some(pos) = q.events.iter().position(|e| {
                !matches!(
                    e["method"].as_str().unwrap_or(""),
                    "Target.attachedToTarget" | "Target.detachedFromTarget" | "Page.windowOpen"
                )
            }) {
                q.events.remove(pos);
            } else {
                q.events.pop_front();
            }
        }
        q.events.push_back(msg);
        self.cv.notify_one();
    }

    fn try_recv(&self, timeout: Duration) -> Result<Option<Value>, String> {
        let mut q = lock(&self.queue);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ev) = q.events.pop_front() {
                return Ok(Some(ev));
            }
            if q.closed {
                return Err("CDP pipe closed by browser".to_owned());
            }
            let Some(rem) = (!timeout.is_zero())
                .then(|| deadline.checked_duration_since(Instant::now()))
                .flatten()
            else {
                return Ok(None);
            };
            let (next, res) = self
                .cv
                .wait_timeout(q, rem)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            q = next;
            if res.timed_out() && q.events.is_empty() && !q.closed {
                return Ok(None);
            }
        }
    }
}

pub(super) struct CdpPipeBus {
    writer: Mutex<BufWriter<File>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    pending: Mutex<PendingMap>,
    sessions: Mutex<HashMap<String, Arc<SessionSlot>>>,
    browser_handler: Mutex<Option<BrowserEventHandler>>,
}

impl CdpPipeBus {
    pub(super) fn start(to_child: File, from_child: File) -> Arc<Self> {
        let bus = Arc::new(Self {
            writer: Mutex::new(BufWriter::new(to_child)),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            browser_handler: Mutex::new(None),
        });
        let reader_bus = Arc::clone(&bus);
        let _ = thread::Builder::new()
            .name("sage-cdp-pipe-rx".to_owned())
            .spawn(move || run_reader(reader_bus, from_child));
        bus
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub(super) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(super) fn set_browser_event_handler(&self, handler: BrowserEventHandler) {
        *lock(&self.browser_handler) = Some(handler);
    }

    pub(super) fn register_session(&self, session_id: String) {
        lock(&self.sessions)
            .entry(session_id)
            .or_insert_with(|| Arc::new(SessionSlot::default()));
    }

    pub(super) fn set_session_interceptor(
        &self,
        session_id: &str,
        interceptor: SessionInterceptor,
    ) {
        let slot = lock(&self.sessions)
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(SessionSlot::default()))
            .clone();
        lock(&slot.queue).interceptor = Some(interceptor);
    }

    pub(super) fn unregister_session(&self, session_id: &str) {
        if let Some(slot) = lock(&self.sessions).remove(session_id) {
            lock(&slot.queue).closed = true;
            slot.cv.notify_all();
        }
    }

    pub(super) fn try_recv_session_event(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<Option<Value>, String> {
        let slot = lock(&self.sessions).get(session_id).cloned();
        let Some(slot) = slot else {
            return if self.is_closed() {
                Err("CDP pipe closed by browser".to_owned())
            } else {
                Ok(None)
            };
        };
        slot.try_recv(timeout)
    }

    pub(super) fn drain_session_events(&self, session_id: &str) -> Vec<Value> {
        lock(&self.sessions)
            .get(session_id)
            .cloned()
            .map_or_else(Vec::new, |s| lock(&s.queue).events.drain(..).collect())
    }

    pub(super) fn send_command_async(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<(), CdpError> {
        let (_, payload) = self.encode_command(session_id, method, params);
        self.write_frame(payload.as_bytes())
    }

    pub(super) fn send_command(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.send_command_timeout(session_id, method, params, IO_TIMEOUT)
    }

    pub(super) fn send_command_timeout(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let (id, payload) = self.encode_command(session_id, method, params);
        self.send_and_wait_inner(id, method, payload.as_bytes(), timeout, false)
    }

    fn encode_command(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> (u64, String) {
        let id = self.next_id();
        let msg = match session_id {
            Some(sid) => json!({ "id": id, "sessionId": sid, "method": method, "params": params }),
            None => json!({ "id": id, "method": method, "params": params }),
        };
        (id, msg.to_string())
    }

    pub(super) fn send_sensitive_command(
        &self,
        id: u64,
        method: &str,
        payload: &mut String,
    ) -> Result<Value, CdpError> {
        let res = self.send_and_wait_inner(id, method, payload.as_bytes(), IO_TIMEOUT, true);
        wipe_string(payload);
        res
    }

    fn send_and_wait_inner(
        &self,
        id: u64,
        method: &str,
        payload: &[u8],
        timeout: Duration,
        unbuffered: bool,
    ) -> Result<Value, CdpError> {
        if self.is_closed() {
            return Err(CdpError::Transport("CDP pipe closed by browser".to_owned()));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        lock(&self.pending).insert(id, tx);
        let write_res = if unbuffered {
            self.write_sensitive_frame(payload)
        } else {
            self.write_frame(payload)
        };
        if let Err(err) = write_res {
            lock(&self.pending).remove(&id);
            return Err(err);
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(CdpError::Command(t))) => Err(CdpError::Command(format!("CDP {method}: {t}"))),
            Ok(Err(err)) => Err(err),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                lock(&self.pending).remove(&id);
                Err(CdpError::Transport(format!(
                    "CDP {method}: timed out waiting for pipe response"
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(CdpError::Transport("CDP pipe closed by browser".to_owned()))
            }
        }
    }

    fn write_frame(&self, payload: &[u8]) -> Result<(), CdpError> {
        check_frame_len(payload)?;
        let mut w = lock(&self.writer);
        w.write_all(payload)
            .and_then(|()| w.write_all(&[0u8]))
            .and_then(|()| w.flush())
            .map_err(|e| CdpError::Transport(format!("CDP pipe write failed: {e}")))
    }

    fn write_sensitive_frame(&self, payload: &[u8]) -> Result<(), CdpError> {
        check_frame_len(payload)?;
        // P3-10: bypass `BufWriter` so secret autofill bytes are never retained in heap memory.
        let mut w = lock(&self.writer);
        w.flush()
            .map_err(|e| CdpError::Transport(format!("CDP pipe flush failed: {e}")))?;
        let mut frame = Vec::with_capacity(payload.len() + 1);
        frame.extend_from_slice(payload);
        frame.push(0u8);
        let res = w
            .get_mut()
            .write_all(&frame)
            .map_err(|e| CdpError::Transport(format!("CDP pipe write failed: {e}")));
        wipe_bytes(&mut frame);
        res
    }

    fn fail_oversized_prefix(&self, prefix: &[u8]) {
        if let Some(id) = std::str::from_utf8(prefix)
            .ok()
            .and_then(|s| s.split_once("\"id\""))
            .and_then(|(_, rest)| rest.trim_start().strip_prefix(':'))
            .and_then(|rest| {
                let digits: String = rest
                    .trim_start()
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                digits.parse::<u64>().ok()
            })
            && let Some(tx) = lock(&self.pending).remove(&id)
        {
            let _ = tx.send(Err(CdpError::Command(
                "Inbound CDP reply exceeded 16 MiB cap".to_owned(),
            )));
        }
    }

    fn mark_all_closed(&self) {
        self.closed.store(true, Ordering::Release);
        for (_, tx) in std::mem::take(&mut *lock(&self.pending)) {
            let _ = tx.send(Err(CdpError::Transport(
                "CDP pipe closed by browser".to_owned(),
            )));
        }
        let sessions: Vec<Arc<SessionSlot>> = lock(&self.sessions).values().cloned().collect();
        for slot in sessions {
            lock(&slot.queue).closed = true;
            slot.cv.notify_all();
        }
    }

    fn dispatch(&self, msg: Value) {
        if let Some(id) = msg.get("id").and_then(Value::as_u64) {
            if let Some(tx) = lock(&self.pending).remove(&id) {
                if let Some(err) = msg.get("error") {
                    let text = err["message"].as_str().unwrap_or("CDP error").to_owned();
                    let _ = tx.send(Err(CdpError::Command(text)));
                } else {
                    let _ = tx.send(Ok(msg["result"].clone()));
                }
            }
            return;
        }
        if let Some(sid) = msg.get("sessionId").and_then(Value::as_str) {
            // P3-2: clone the slot and drop `self.sessions` mutex BEFORE calling `send_command_async`
            // so a blocking pipe write on the reader thread never holds the sessions lock.
            let slot = lock(&self.sessions).get(sid).cloned();
            if let Some(slot) = slot {
                let interceptor = lock(&slot.queue).interceptor.clone();
                if let Some((method, params)) = interceptor.and_then(|f| f(&msg)) {
                    let _ = self.send_command_async(Some(sid), method, params);
                    return;
                }
                slot.push(msg);
            }
            return;
        }
        if let Some(handler) = lock(&self.browser_handler).as_mut() {
            handler(msg);
        }
    }
}

fn check_frame_len(payload: &[u8]) -> Result<(), CdpError> {
    (payload.len() <= MAX_FRAME_BYTES)
        .then_some(())
        .ok_or_else(|| CdpError::Command("Outgoing CDP message exceeds 16 MiB cap".to_owned()))
}

fn run_reader(bus: Arc<CdpPipeBus>, from_child: File) {
    let mut reader = BufReader::new(from_child);
    let mut buf = Vec::with_capacity(4096);
    while {
        buf.clear();
        matches!(
            reader
                .by_ref()
                .take((MAX_FRAME_BYTES + 1) as u64)
                .read_until(0u8, &mut buf),
            Ok(n) if n > 0
        )
    } {
        if buf.len() > MAX_FRAME_BYTES {
            // Y7 (P2-6): drain through the next NUL and fail only this command `id`.
            bus.fail_oversized_prefix(&buf[..buf.len().min(512)]);
            if buf.last() != Some(&0u8) && !drain_to_nul(&mut reader) {
                break;
            }
            continue;
        }
        if buf.last() == Some(&0u8) {
            buf.pop();
        }
        if !buf.is_empty()
            && let Ok(msg) = serde_json::from_slice::<Value>(&buf)
        {
            bus.dispatch(msg);
        }
    }
    bus.mark_all_closed();
}

fn drain_to_nul(reader: &mut BufReader<File>) -> bool {
    loop {
        match reader.fill_buf() {
            Ok([]) | Err(_) => return false,
            Ok(avail) => {
                if let Some(pos) = avail.iter().position(|&b| b == 0u8) {
                    reader.consume(pos + 1);
                    return true;
                }
                let n = avail.len();
                reader.consume(n);
            }
        }
    }
}

pub(super) fn wipe_bytes(bytes: &mut [u8]) {
    for b in bytes {
        // SAFETY: Each reference points to valid initialized memory inside `bytes`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub(super) fn wipe_string(s: &mut String) {
    // SAFETY: Writing zero bytes preserves UTF-8 validity (ASCII NUL) before clearing.
    unsafe { wipe_bytes(s.as_bytes_mut()) };
    s.clear();
}
