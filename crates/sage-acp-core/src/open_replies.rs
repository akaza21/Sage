use std::collections::BTreeMap;

use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::ItemLifecycle,
};
use sage_core::{limits::LIMITS, text::clip_utf8};

use crate::ReplyStream;

const PLANS_CLOSED_AT_TURN_END: usize = 4;

#[derive(Debug, Default)]
pub struct OpenReplies {
    streams: BTreeMap<String, ReplyStream>,
    bytes: usize,
    open: BTreeMap<String, (ExternalId, NormalizedPayload)>,
}

pub struct ShownReply {
    pub external_key: ExternalId,
    pub lifecycle: ItemLifecycle,
    pub payload: NormalizedPayload,
}

impl OpenReplies {
    pub fn tracked(&self) -> usize {
        let plans = self.open.values().filter(|(_, payload)| is_plan(payload));
        self.streams.len() + plans.count()
    }

    pub fn has_stream(&self, key: &str) -> bool {
        self.streams.contains_key(key)
    }

    pub fn is_open(&self, key: &str) -> bool {
        self.open.contains_key(key)
    }

    pub fn room(&self, key: &str) -> usize {
        let sent = self.streams.get(key).map_or(0, ReplyStream::len);
        (LIMITS.wire.normalized_item_bytes as usize)
            .saturating_sub(sent)
            .min((LIMITS.wire.item_bytes_per_turn as usize).saturating_sub(self.bytes))
    }

    pub fn append(&mut self, key: &str, chunk: &str) -> bool {
        let chunk = clip_utf8(chunk, self.room(key));
        let stream = self.streams.entry(key.to_owned()).or_default();
        let kept = stream.push(chunk).is_ok();
        if kept {
            self.bytes += chunk.len();
        }
        kept
    }

    pub fn text(&mut self, key: &str, complete: bool) -> String {
        let stream = self.streams.entry(key.to_owned()).or_default();
        if complete {
            stream.finished()
        } else {
            stream.streaming()
        }
    }

    pub fn remember(&mut self, external_key: &ExternalId, payload: &NormalizedPayload) {
        self.open.insert(
            external_key.as_str().to_owned(),
            (external_key.clone(), payload.clone()),
        );
    }

    pub fn close(&mut self, key: &str) -> Option<ShownReply> {
        let (external_key, payload) = self.open.remove(key)?;
        Some(self.whole(external_key, payload, ItemLifecycle::Completed))
    }

    pub fn close_superseded(
        &mut self,
        active: &str,
        same_kind: impl Fn(&NormalizedPayload) -> bool,
    ) -> Option<ShownReply> {
        let (key, _) = self.open.iter().find(|(key, (_, payload))| {
            key.as_str() != active && !is_plan(payload) && same_kind(payload)
        })?;
        let key = key.clone();
        self.close(&key)
    }

    pub fn close_all(&mut self, delivered: bool) -> Vec<ShownReply> {
        let mut plans = 0;
        let mut shown = Vec::new();
        for (external_key, payload) in std::mem::take(&mut self.open).into_values() {
            if is_plan(&payload) {
                plans += 1;
                if plans > PLANS_CLOSED_AT_TURN_END {
                    continue;
                }
            }
            if delivered {
                shown.push(self.whole(external_key, payload, ItemLifecycle::Completed));
            } else if self.has_stream(external_key.as_str()) {
                shown.push(self.whole(external_key, payload, ItemLifecycle::Streaming));
            }
        }
        shown
    }

    pub fn held_back(&mut self) -> Vec<ShownReply> {
        let open: Vec<_> = self
            .open
            .values()
            .filter(|(key, _)| self.has_stream(key.as_str()))
            .cloned()
            .collect();
        open.into_iter()
            .filter_map(|(key, shown)| {
                let whole = self.whole(key, shown.clone(), ItemLifecycle::Streaming);
                (whole.payload != shown).then_some(whole)
            })
            .collect()
    }

    fn whole(
        &mut self,
        external_key: ExternalId,
        mut payload: NormalizedPayload,
        lifecycle: ItemLifecycle,
    ) -> ShownReply {
        let finished = self
            .streams
            .get_mut(external_key.as_str())
            .and_then(|stream| SafeText::new("text", stream.finished()).ok());
        if let (
            Some(finished),
            NormalizedPayload::Text { text, .. }
            | NormalizedPayload::ThoughtSummary { summary: text, .. },
        ) = (finished, &mut payload)
        {
            *text = finished;
        }
        ShownReply {
            external_key,
            lifecycle,
            payload,
        }
    }
}

fn is_plan(payload: &NormalizedPayload) -> bool {
    matches!(payload, NormalizedPayload::PlanEntries { .. })
}
