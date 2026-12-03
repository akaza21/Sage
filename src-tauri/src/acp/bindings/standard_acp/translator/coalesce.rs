//! Bounded 50ms streaming delta coalescer for Standard ACP text and thought
//! snapshots. Always preserves the cumulative-snapshot invariant: every flush
//! emits the latest full snapshot of the item so far (never raw deltas).

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::ItemLifecycle};

use super::AdapterEvent;

pub(crate) const STREAM_COALESCE_MS: u64 = 50;
pub(crate) const STREAM_COALESCE_MAX_DELTA_BYTES: usize = 16 * 1024;
const MAX_TRACKED_KEYS: usize = 512;

struct BufferedSnapshot {
    key: String,
    event: AdapterEvent,
    deadline: Instant,
    base_bytes: usize,
    current_bytes: usize,
}

#[derive(Default)]
pub(crate) struct StreamCoalescer {
    emitted_keys: BTreeSet<String>,
    last_emitted_bytes: usize,
    last_emitted_key: Option<String>,
    pending: Option<BufferedSnapshot>,
}

impl StreamCoalescer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&mut self) {
        self.emitted_keys.clear();
        self.last_emitted_bytes = 0;
        self.last_emitted_key = None;
        self.pending = None;
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|entry| entry.deadline)
    }

    /// Processes translated events for one inbound frame at `now`, returning
    /// the events that should be published now.
    pub(crate) fn push(&mut self, events: Vec<AdapterEvent>, now: Instant) -> Vec<AdapterEvent> {
        let mut out = Vec::with_capacity(events.len() + 1);
        for event in events {
            if let Some((key, byte_len)) = streaming_text_key_and_len(&event) {
                let is_first_for_key = !self.emitted_keys.contains(key);
                if is_first_for_key {
                    self.flush_into(&mut out, Some(key));
                    if self.emitted_keys.len() < MAX_TRACKED_KEYS {
                        self.emitted_keys.insert(key.to_owned());
                    }
                    self.last_emitted_key = Some(key.to_owned());
                    self.last_emitted_bytes = byte_len;
                    out.push(event);
                    continue;
                }
                // Same item already emitted earlier in this turn: coalesce unless
                // the buffered key differs, the 50ms window expired, or growth
                // exceeded 16 KiB since the last flush.
                if let Some(pending) = &mut self.pending {
                    if pending.key == key {
                        pending.event = event;
                        pending.current_bytes = byte_len;
                        let growth = pending.current_bytes.saturating_sub(pending.base_bytes);
                        if now >= pending.deadline || growth > STREAM_COALESCE_MAX_DELTA_BYTES {
                            let flushed = self.pending.take().expect("pending");
                            self.last_emitted_key = Some(flushed.key);
                            self.last_emitted_bytes = flushed.current_bytes;
                            out.push(flushed.event);
                        }
                        continue;
                    }
                    self.flush_into(&mut out, Some(key));
                }
                let base_bytes = if self.last_emitted_key.as_deref() == Some(key) {
                    self.last_emitted_bytes
                } else {
                    0
                };
                if byte_len.saturating_sub(base_bytes) > STREAM_COALESCE_MAX_DELTA_BYTES {
                    self.last_emitted_key = Some(key.to_owned());
                    self.last_emitted_bytes = byte_len;
                    out.push(event);
                } else {
                    self.pending = Some(BufferedSnapshot {
                        key: key.to_owned(),
                        event,
                        deadline: now + Duration::from_millis(STREAM_COALESCE_MS),
                        base_bytes,
                        current_bytes: byte_len,
                    });
                }
                continue;
            }
            // Any non-streaming event (thought/text completion, tool_call, plan,
            // usage, error, terminal) flushes buffered streaming text ahead of it,
            // skipping redundant emission if this event already carries the same key.
            let incoming_key = item_key(&event);
            self.flush_into(&mut out, incoming_key);
            out.push(event);
        }
        if out.is_empty() {
            out.push(AdapterEvent::Absorbed);
        }
        out
    }

    /// Flushes any due buffered snapshot at `now`.
    pub(crate) fn poll(&mut self, now: Instant) -> Option<Vec<AdapterEvent>> {
        let due = self
            .pending
            .as_ref()
            .is_some_and(|entry| now >= entry.deadline);
        if !due {
            return None;
        }
        let flushed = self.pending.take()?;
        self.last_emitted_key = Some(flushed.key);
        self.last_emitted_bytes = flushed.current_bytes;
        Some(vec![flushed.event])
    }

    /// Immediately drains any buffered snapshot (used before permission /
    /// elicitation prompts or on unexpected EOF / crash recovery).
    pub(crate) fn drain(&mut self) -> Vec<AdapterEvent> {
        let Some(flushed) = self.pending.take() else {
            return Vec::new();
        };
        self.last_emitted_key = Some(flushed.key);
        self.last_emitted_bytes = flushed.current_bytes;
        vec![flushed.event]
    }

    fn flush_into(&mut self, out: &mut Vec<AdapterEvent>, skip_key: Option<&str>) {
        if let Some(flushed) = self.pending.take() {
            let superseded = skip_key.is_some_and(|key| key == flushed.key);
            self.last_emitted_key = Some(flushed.key);
            self.last_emitted_bytes = flushed.current_bytes;
            if !superseded {
                out.push(flushed.event);
            }
        }
    }
}

fn streaming_text_key_and_len(event: &AdapterEvent) -> Option<(&str, usize)> {
    match event {
        AdapterEvent::Item {
            external_key,
            lifecycle: ItemLifecycle::Streaming,
            payload: NormalizedPayload::Text { text },
            ..
        } => Some((external_key.as_str(), text.as_str().len())),
        AdapterEvent::Item {
            external_key,
            lifecycle: ItemLifecycle::Streaming,
            payload: NormalizedPayload::ThoughtSummary { summary },
            ..
        } => Some((external_key.as_str(), summary.as_str().len())),
        _ => None,
    }
}

fn item_key(event: &AdapterEvent) -> Option<&str> {
    match event {
        AdapterEvent::Item { external_key, .. } => Some(external_key.as_str()),
        _ => None,
    }
}
