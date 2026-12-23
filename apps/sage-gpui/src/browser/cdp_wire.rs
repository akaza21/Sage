//! Low-level CDP wire & session-queue primitives: top-level JSON `"id"` parsing for oversized
//! replies (`BB18`, `P3-11`), volatile byte wiping for credential frames, and bounded per-session
//! event queues (`W3`, `P2-3`).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(super) use sage_core::text::{wipe_bytes, wipe_string};
use serde_json::Value;

pub(super) const MAX_SESSION_EVENTS: usize = 128;
pub(super) const PIPE_CLOSED_ERR: &str = "CDP pipe closed by browser";

pub(super) type SessionInterceptor =
    Arc<dyn Fn(&Value) -> Option<(&'static str, Value)> + Send + Sync>;

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Default)]
pub(super) struct SessionQueue {
    pub(super) events: VecDeque<Value>,
    pub(super) closed: bool,
    pub(super) wake: bool,
    pub(super) interceptor: Option<SessionInterceptor>,
}

#[derive(Default)]
pub(super) struct SessionSlot {
    pub(super) queue: Mutex<SessionQueue>,
    pub(super) cv: Condvar,
}

impl SessionSlot {
    pub(super) fn push(&self, msg: Value) {
        let mut queue = lock(&self.queue);
        if queue.closed {
            return;
        }
        if queue.events.len() >= MAX_SESSION_EVENTS {
            // P3-6 / P2-3: evict oldest low-priority event before dropping navigation or target lifecycle events.
            if let Some(pos) = queue.events.iter().position(|ev| {
                !matches!(
                    ev["method"].as_str().unwrap_or(""),
                    "Target.attachedToTarget"
                        | "Target.detachedFromTarget"
                        | "Page.windowOpen"
                        | "Page.frameNavigated"
                        | "Page.screencastFrame"
                )
            }) {
                queue.events.remove(pos);
            } else {
                queue.events.pop_front();
            }
        }
        queue.events.push_back(msg);
        self.cv.notify_one();
    }

    pub(super) fn wake(&self) {
        lock(&self.queue).wake = true;
        self.cv.notify_one();
    }

    pub(super) fn try_recv(&self, timeout: Duration) -> Result<Option<Value>, String> {
        let mut queue = lock(&self.queue);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ev) = queue.events.pop_front() {
                return Ok(Some(ev));
            }
            if queue.closed {
                return Err(PIPE_CLOSED_ERR.into());
            }
            if std::mem::take(&mut queue.wake) {
                return Ok(None);
            }
            let Some(remaining) = (!timeout.is_zero())
                .then(|| deadline.checked_duration_since(Instant::now()))
                .flatten()
            else {
                return Ok(None);
            };
            let (next, wait_res) = self
                .cv
                .wait_timeout(queue, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queue = next;
            if wait_res.timed_out() && queue.events.is_empty() && !queue.closed {
                return Ok(None);
            }
        }
    }
}

pub(super) fn drain_to_nul(reader: &mut BufReader<File>) -> bool {
    loop {
        let Ok(avail) = reader.fill_buf() else {
            return false;
        };
        if avail.is_empty() {
            return false;
        }
        if let Some(pos) = avail.iter().position(|&b| b == 0) {
            reader.consume(pos + 1);
            return true;
        }
        let n = avail.len();
        reader.consume(n);
    }
}

/// Parses a top-level unsigned `"id"` field from a truncated JSON object prefix (`BB18`, `P3-11`),
/// ignoring nested `"id"` keys inside `"params"` or strings and safely handling prefixes split
/// mid-UTF-8 codepoint via `valid_up_to()`.
pub fn extract_top_level_cdp_id(prefix: &[u8]) -> Option<u64> {
    let valid_len = match std::str::from_utf8(prefix) {
        Ok(s) => s.len(),
        Err(err) => err.valid_up_to(),
    };
    let slice = &prefix[..valid_len];
    let text = std::str::from_utf8(slice).ok()?;
    let (mut idx, mut depth) = (0usize, 0usize);
    while let Some(&byte) = slice.get(idx) {
        match byte {
            b'{' | b'[' => {
                depth += 1;
                idx += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                idx += 1;
            }
            b'"' => {
                let start = idx + 1;
                idx += 1;
                while idx < slice.len() && slice[idx] != b'"' {
                    idx += 1 + usize::from(slice[idx] == b'\\');
                }
                let key = text.get(start..idx)?;
                idx = (idx + 1).min(slice.len());
                while slice.get(idx).is_some_and(u8::is_ascii_whitespace) {
                    idx += 1;
                }
                if depth == 1 && key == "id" && slice.get(idx) == Some(&b':') {
                    let rest = text[idx + 1..].trim_start();
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    let delim = rest
                        .as_bytes()
                        .get(digits)
                        .is_none_or(|c| matches!(c, b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n'));
                    return (digits > 0 && delim)
                        .then(|| rest[..digits].parse().ok())
                        .flatten();
                }
            }
            _ => idx += 1,
        }
    }
    None
}
