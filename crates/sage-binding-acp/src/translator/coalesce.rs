use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::ItemLifecycle};

use super::AdapterEvent;

const STREAM_COALESCE: Duration = Duration::from_millis(50);
const STREAM_COALESCE_MAX_DELTA_BYTES: usize = 16 * 1024;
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
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|entry| entry.deadline)
    }

    pub(crate) fn push(&mut self, events: Vec<AdapterEvent>, now: Instant) -> Vec<AdapterEvent> {
        let mut out = Vec::with_capacity(events.len() + 1);
        for event in events {
            let Some((key, byte_len)) = streaming_text_key_and_len(&event) else {
                self.flush_into(&mut out, item_key(&event));
                out.push(event);
                continue;
            };
            let first = !self.emitted_keys.contains(key);
            if first && self.emitted_keys.len() < MAX_TRACKED_KEYS {
                self.emitted_keys.insert(key.to_owned());
            }
            let held = self.pending.take_if(|pending| !first && pending.key == key);
            if held.is_none() {
                self.flush_into(&mut out, Some(key));
            }
            let (base_bytes, deadline) = match &held {
                Some(held) => (held.base_bytes, held.deadline),
                None if self.last_emitted_key.as_deref() == Some(key) => {
                    (self.last_emitted_bytes, now + STREAM_COALESCE)
                }
                None => (0, now + STREAM_COALESCE),
            };
            let entry = BufferedSnapshot {
                key: key.to_owned(),
                event,
                deadline,
                base_bytes,
                current_bytes: byte_len,
            };
            let growth = byte_len.saturating_sub(base_bytes);
            if first || now >= deadline || growth > STREAM_COALESCE_MAX_DELTA_BYTES {
                out.push(self.emitted(entry));
            } else {
                self.pending = Some(entry);
            }
        }
        if out.is_empty() {
            out.push(AdapterEvent::Absorbed);
        }
        out
    }

    pub(crate) fn poll(&mut self, now: Instant) -> Option<Vec<AdapterEvent>> {
        let due = self
            .pending
            .as_ref()
            .is_some_and(|entry| now >= entry.deadline);
        if !due {
            return None;
        }
        Some(self.drain())
    }

    pub(crate) fn drain(&mut self) -> Vec<AdapterEvent> {
        let mut out = Vec::new();
        self.flush_into(&mut out, None);
        out
    }

    fn emitted(&mut self, entry: BufferedSnapshot) -> AdapterEvent {
        self.last_emitted_key = Some(entry.key);
        self.last_emitted_bytes = entry.current_bytes;
        entry.event
    }

    fn flush_into(&mut self, out: &mut Vec<AdapterEvent>, skip_key: Option<&str>) {
        if let Some(entry) = self.pending.take() {
            let superseded = skip_key == Some(entry.key.as_str());
            let event = self.emitted(entry);
            if !superseded {
                out.push(event);
            }
        }
    }
}

fn streaming_text_key_and_len(event: &AdapterEvent) -> Option<(&str, usize)> {
    let AdapterEvent::Item {
        external_key,
        lifecycle: ItemLifecycle::Streaming,
        payload:
            NormalizedPayload::Text { text, .. }
            | NormalizedPayload::ThoughtSummary { summary: text, .. },
        ..
    } = event
    else {
        return None;
    };
    Some((external_key.as_str(), text.as_str().len()))
}

fn item_key(event: &AdapterEvent) -> Option<&str> {
    match event {
        AdapterEvent::Item { external_key, .. } => Some(external_key.as_str()),
        _ => None,
    }
}
