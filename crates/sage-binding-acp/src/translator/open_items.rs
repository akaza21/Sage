use sage_acp_core::ShownReply;
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::ItemLifecycle};

use super::decode::turn_scoped_key;
use super::{AdapterEvent, StandardAcpTranslator, Translated, TranslationError};

impl From<ShownReply> for AdapterEvent {
    fn from(reply: ShownReply) -> Self {
        Self::item(reply.external_key, reply.lifecycle, reply.payload)
    }
}

fn block_key(base: &str, block: u32) -> String {
    match block {
        0 => base.to_owned(),
        block => format!("{base}-{block}"),
    }
}

impl StandardAcpTranslator {
    pub(super) fn thought_base(&self) -> String {
        block_key("thought", self.turn.thought_block)
    }

    pub(super) fn message_base(&self) -> String {
        block_key("agent-message", self.turn.message_block)
    }

    pub(crate) fn advance_message_block(&mut self) -> Translated {
        let closed = self.close_block(&self.message_base())?;
        self.turn.message_block += u32::from(closed.is_some());
        Ok(Vec::from_iter(closed))
    }

    pub(super) fn close_thought_block(&mut self) -> Translated {
        let closed = self.close_block(&self.thought_base())?;
        self.turn.thought_block += u32::from(closed.is_some());
        Ok(Vec::from_iter(closed))
    }

    fn close_block(&mut self, base: &str) -> Result<Option<AdapterEvent>, TranslationError> {
        let key = turn_scoped_key(base, self.turn_scope())?;
        Ok(self.turn.replies.close(key.as_str()).map(Into::into))
    }

    pub(super) fn remember_open(&mut self, events: &mut Vec<AdapterEvent>) {
        let mut ended = Vec::new();
        for event in events.iter() {
            if let AdapterEvent::Item {
                external_key,
                lifecycle: ItemLifecycle::Streaming,
                payload:
                    payload @ (NormalizedPayload::Text { .. }
                    | NormalizedPayload::ThoughtSummary { .. }
                    | NormalizedPayload::PlanEntries { .. }),
                ..
            } = event
            {
                let kind = std::mem::discriminant(payload);
                let superseded = self
                    .turn
                    .replies
                    .close_superseded(external_key.as_str(), |open| {
                        std::mem::discriminant(open) == kind
                    });
                ended.extend(superseded.map(Into::into));
                self.turn.replies.remember(external_key, payload);
            }
        }
        events.splice(0..0, ended);
    }

    pub fn unfinished_replies(&mut self) -> Vec<AdapterEvent> {
        if self.pending_prompt.is_none() {
            return Vec::new();
        }
        let unfinished = self.turn.replies.close_all(false);
        unfinished.into_iter().map(Into::into).collect()
    }
}
