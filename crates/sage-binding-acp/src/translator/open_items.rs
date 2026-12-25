use sage_acp_core::ShownReply;
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::ItemLifecycle};
use sage_core::limits::LIMITS;

use super::decode::turn_scoped_key;
use super::{AdapterEvent, StandardAcpTranslator, TranslationError};

impl From<ShownReply> for AdapterEvent {
    fn from(reply: ShownReply) -> Self {
        Self::Item {
            external_key: reply.external_key,
            lifecycle: reply.lifecycle,
            tool_state: None,
            payload: reply.payload,
        }
    }
}

impl StandardAcpTranslator {
    pub(super) fn thought_base(&self) -> String {
        match self.thought_block {
            0 => "thought".to_owned(),
            block => format!("thought-{block}"),
        }
    }

    pub(super) fn message_base(&self) -> String {
        match self.message_block {
            0 => "agent-message".to_owned(),
            block => format!("agent-message-{block}"),
        }
    }

    pub(crate) fn advance_message_block(&mut self) -> Result<Vec<AdapterEvent>, TranslationError> {
        let key = turn_scoped_key(&self.message_base(), self.turn_scope())?;
        let closed = self.replies.close(key.as_str());
        if closed.is_some() {
            self.message_block = self.message_block.saturating_add(1);
        }
        Ok(closed.into_iter().map(Into::into).collect())
    }

    pub(super) fn close_thought_block(&mut self) -> Result<Vec<AdapterEvent>, TranslationError> {
        let key = turn_scoped_key(&self.thought_base(), self.turn_scope())?;
        let closed = self.replies.close(key.as_str());
        if closed.is_some() {
            self.thought_block = self.thought_block.saturating_add(1);
        }
        Ok(closed.into_iter().map(Into::into).collect())
    }

    pub(super) fn admit_open_item(&self, key: &str) -> Result<(), TranslationError> {
        if !self.replies.is_open(key)
            && self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(TranslationError::ItemLimit);
        }
        Ok(())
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
                    .replies
                    .close_superseded(external_key.as_str(), |open| {
                        std::mem::discriminant(open) == kind
                    });
                ended.extend(superseded.map(Into::into));
                self.replies.remember(external_key, payload);
            }
        }
        events.splice(0..0, ended);
    }

    pub fn unfinished_replies(&mut self) -> Vec<AdapterEvent> {
        if self.pending_prompt.is_none() {
            return Vec::new();
        }
        let unfinished = self.replies.close_all(false);
        unfinished.into_iter().map(Into::into).collect()
    }
}
