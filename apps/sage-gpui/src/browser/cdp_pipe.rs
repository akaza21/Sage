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

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::cdp_wire::{
    PIPE_CLOSED_ERR, SessionInterceptor, SessionSlot, drain_to_nul, extract_top_level_cdp_id, lock,
    wipe_bytes, wipe_string,
};

#[derive(Debug, Clone)]
pub(super) enum CdpError {
    Transport(String),
    Timeout(String),
    Command(String),
}

impl CdpError {
    pub(super) fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Transport(msg) | Self::Timeout(msg) | Self::Command(msg) => msg,
        }
    }
}

pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const INPUT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

type CommandResult = Result<Value, CdpError>;
pub(super) type CommandReply = mpsc::Receiver<CommandResult>;
type PendingMap = HashMap<u64, mpsc::SyncSender<CommandResult>>;
type BrowserEventHandler = Box<dyn FnMut(Value) + Send>;

pub(super) struct CdpPipeBus {
    writer: Mutex<BufWriter<File>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    pending: Mutex<PendingMap>,
    sessions: Mutex<HashMap<String, Arc<SessionSlot>>>,
    target_sessions: Mutex<HashMap<String, String>>,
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
            target_sessions: Mutex::new(HashMap::new()),
            browser_handler: Mutex::new(None),
        });
        let reader_bus = Arc::clone(&bus);
        let _ = thread::Builder::new()
            .name("sage-cdp-pipe-rx".into())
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
        lock(&self.sessions).entry(session_id).or_default();
    }
    pub(super) fn set_session_interceptor(
        &self,
        session_id: &str,
        interceptor: SessionInterceptor,
    ) {
        let slot = lock(&self.sessions)
            .entry(session_id.to_owned())
            .or_default()
            .clone();
        lock(&slot.queue).interceptor = Some(interceptor);
    }
    pub(super) fn unregister_session(&self, session_id: &str) {
        // Drop `self.sessions` lock before locking the slot queue.
        lock(&self.target_sessions).retain(|_, s| s != session_id);
        let slot = lock(&self.sessions).remove(session_id);
        if let Some(slot) = slot {
            lock(&slot.queue).closed = true;
            slot.cv.notify_all();
        }
    }

    pub(super) fn wake_session(&self, session_id: &str) {
        let slot = lock(&self.sessions).get(session_id).cloned();
        if let Some(slot) = slot {
            slot.wake();
        }
    }

    pub(super) fn wake_session_for_target(&self, target_id: &str) {
        let sid = lock(&self.target_sessions).get(target_id).cloned();
        if let Some(sid) = sid {
            self.wake_session(&sid);
        }
    }

    pub(super) fn try_recv_session_event(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<Option<Value>, String> {
        // P1-1: clone the Arc and release `self.sessions` BEFORE blocking on the slot condvar;
        // holding `self.sessions` across `try_recv` starves the reader thread and freezes frames.
        let slot = lock(&self.sessions).get(session_id).cloned();
        match slot {
            Some(slot) => slot.try_recv(timeout),
            None if self.is_closed() => Err(PIPE_CLOSED_ERR.to_owned()),
            None => Ok(None),
        }
    }

    pub(super) fn drain_session_events(&self, session_id: &str) -> Vec<Value> {
        let slot = lock(&self.sessions).get(session_id).cloned();
        slot.map_or_else(Vec::new, |slot| {
            lock(&slot.queue).events.drain(..).collect()
        })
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

    pub(super) fn send_command_deferred(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<CommandReply, CdpError> {
        let (id, payload) = self.encode_command(session_id, method, params);
        self.send_tracked(id, payload.as_bytes(), false)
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

    fn send_tracked(
        &self,
        id: u64,
        payload: &[u8],
        unbuffered: bool,
    ) -> Result<CommandReply, CdpError> {
        if self.is_closed() {
            return Err(CdpError::Transport(PIPE_CLOSED_ERR.into()));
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
        Ok(rx)
    }

    fn send_and_wait_inner(
        &self,
        id: u64,
        method: &str,
        payload: &[u8],
        timeout: Duration,
        unbuffered: bool,
    ) -> Result<Value, CdpError> {
        let rx = self.send_tracked(id, payload, unbuffered)?;
        match rx.recv_timeout(timeout) {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(CdpError::Command(t))) => Err(CdpError::Command(format!("CDP {method}: {t}"))),
            Ok(Err(err)) => Err(err),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                lock(&self.pending).remove(&id);
                Err(CdpError::Timeout(format!("CDP {method}: timed out")))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(CdpError::Transport(PIPE_CLOSED_ERR.into()))
            }
        }
    }

    fn write_frame(&self, payload: &[u8]) -> Result<(), CdpError> {
        check_frame_len(payload)?;
        let mut w = lock(&self.writer);
        w.write_all(payload)
            .and_then(|()| w.write_all(&[0]))
            .and_then(|()| w.flush())
            .map_err(|e| CdpError::Transport(format!("CDP pipe write failed: {e}")))
    }

    fn write_sensitive_frame(&self, payload: &[u8]) -> Result<(), CdpError> {
        check_frame_len(payload)?;
        let mut w = lock(&self.writer);
        w.flush()
            .map_err(|e| CdpError::Transport(format!("CDP pipe flush failed: {e}")))?;
        let mut frame = Vec::with_capacity(payload.len() + 1);
        frame.extend_from_slice(payload);
        frame.push(0);
        let res = w
            .get_mut()
            .write_all(&frame)
            .map_err(|e| CdpError::Transport(format!("CDP pipe write failed: {e}")));
        wipe_bytes(&mut frame);
        res
    }

    fn fail_oversized_prefix(&self, prefix: &[u8]) {
        if let Some(id) = extract_top_level_cdp_id(prefix)
            && let Some(tx) = lock(&self.pending).remove(&id)
        {
            let _ = tx.send(Err(CdpError::Command(
                "Inbound CDP reply exceeded 16 MiB cap".into(),
            )));
        }
    }

    fn mark_all_closed(&self) {
        self.closed.store(true, Ordering::Release);
        let pending = std::mem::take(&mut *lock(&self.pending));
        for (_, tx) in pending {
            let _ = tx.send(Err(CdpError::Transport(PIPE_CLOSED_ERR.into())));
        }
        let slots: Vec<Arc<SessionSlot>> = lock(&self.sessions).values().cloned().collect();
        for slot in slots {
            lock(&slot.queue).closed = true;
            slot.cv.notify_all();
        }
    }

    pub(super) fn attach_target_id(&self, target_id: &str) -> Result<String, String> {
        self.attach_target_id_timeout(target_id, IO_TIMEOUT)
    }

    pub(super) fn attach_target_id_timeout(
        &self,
        target_id: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        let attached = self
            .send_command_timeout(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                timeout,
            )
            .map_err(|e| e.into_message())?;
        let session_id = attached["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Chromium Target.attachToTarget missing sessionId".to_owned())?
            .to_owned();
        self.register_session(session_id.clone());
        lock(&self.target_sessions).insert(target_id.to_owned(), session_id.clone());
        Ok(session_id)
    }

    pub(super) fn attach_page_target_timeout(
        &self,
        url_prefix: Option<&str>,
        timeout: Duration,
    ) -> Result<Option<String>, String> {
        let res = self
            .send_command_timeout(None, "Target.getTargets", json!({}), timeout)
            .map_err(|e| e.into_message())?;
        let Some(tid) = res["targetInfos"].as_array().and_then(|infos| {
            infos
                .iter()
                .find(|t| {
                    t["type"].as_str() == Some("page")
                        && url_prefix
                            .is_none_or(|p| t["url"].as_str().is_some_and(|u| u.starts_with(p)))
                })
                .and_then(|t| t["targetId"].as_str())
                .filter(|s| !s.is_empty())
        }) else {
            return Ok(None);
        };
        self.attach_target_id_timeout(tid, timeout).map(Some)
    }

    fn dispatch(&self, msg: Value) {
        if let Some(id) = msg.get("id").and_then(Value::as_u64) {
            let pending_tx = lock(&self.pending).remove(&id);
            if let Some(tx) = pending_tx {
                let res = match msg.get("error") {
                    Some(e) => Err(CdpError::Command(
                        e["message"].as_str().unwrap_or("CDP error").into(),
                    )),
                    None => Ok(msg["result"].clone()),
                };
                let _ = tx.send(res);
            }
            return;
        }
        if let Some(sid) = msg.get("sessionId").and_then(Value::as_str) {
            // P1-1 / P3-2: release `self.sessions` BEFORE running the interceptor or writing to
            // the pipe so concurrent callers never stall or deadlock on the session map.
            if msg["method"].as_str() == Some("Target.attachedToTarget")
                && let Some(handler) = lock(&self.browser_handler).as_mut()
            {
                handler(msg.clone());
            }
            let slot = lock(&self.sessions).get(sid).cloned();
            if let Some(slot) = slot {
                let interceptor = lock(&slot.queue).interceptor.clone();
                if let Some((method, params)) = interceptor.and_then(|f| f(&msg)) {
                    let _ = self.send_command_async(Some(sid), method, params);
                } else {
                    slot.push(msg);
                }
            }
            return;
        }
        if msg["method"].as_str() == Some("Target.targetInfoChanged")
            && let Some(tid) = msg
                .pointer("/params/targetInfo/targetId")
                .and_then(Value::as_str)
            && let Some(sid) = lock(&self.target_sessions).get(tid).cloned()
            && let Some(slot) = lock(&self.sessions).get(&sid).cloned()
        {
            slot.push(msg.clone());
        }
        if let Some(handler) = lock(&self.browser_handler).as_mut() {
            handler(msg);
        }
    }
}

fn check_frame_len(payload: &[u8]) -> Result<(), CdpError> {
    (payload.len() <= MAX_FRAME_BYTES)
        .then_some(())
        .ok_or_else(|| CdpError::Command("Outgoing CDP message exceeds 16 MiB cap".into()))
}

fn run_reader(bus: Arc<CdpPipeBus>, from_child: File) {
    let mut reader = BufReader::new(from_child);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        let Ok(n) = reader
            .by_ref()
            .take((MAX_FRAME_BYTES + 1) as u64)
            .read_until(0, &mut buf)
        else {
            break;
        };
        if n == 0 {
            break;
        }
        if buf.len() > MAX_FRAME_BYTES {
            bus.fail_oversized_prefix(&buf[..buf.len().min(512)]);
            if buf.last() != Some(&0) && !drain_to_nul(&mut reader) {
                break;
            }
            continue;
        }
        if buf.last() == Some(&0) {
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
