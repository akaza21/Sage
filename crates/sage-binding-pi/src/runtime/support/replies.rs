use sage_acp_core::{AdapterEvent, AdapterRuntimeError, OrAdapterError, ReplyStream};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_core::{limits::LIMITS, text::clip_utf8};

use super::{super::PiRuntime, identity::external};

const REPLY_BYTES: usize = if LIMITS.wire.normalized_item_bytes < LIMITS.wire.item_bytes_per_turn {
    LIMITS.wire.normalized_item_bytes as usize
} else {
    LIMITS.wire.item_bytes_per_turn as usize
};

pub(in crate::runtime) struct OpenReply {
    id: ExternalId,
    stream: ReplyStream,
}

impl OpenReply {
    fn new(id: ExternalId) -> Self {
        Self {
            id,
            stream: ReplyStream::default(),
        }
    }

    fn push(&mut self, delta: &str) -> Result<(ExternalId, String), AdapterRuntimeError> {
        let room = REPLY_BYTES.saturating_sub(self.stream.len());
        let kept = clip_utf8(delta, room);
        if !kept.is_empty() {
            let _ = self.stream.push(kept);
        }
        Ok((self.id.clone(), bounded(self.stream.streaming())?))
    }

    fn close(mut self) -> Result<(ExternalId, String), AdapterRuntimeError> {
        let shown = bounded(self.stream.finished())?;
        Ok((self.id, shown))
    }
}

fn bounded(shown: String) -> Result<String, AdapterRuntimeError> {
    if shown.len() > REPLY_BYTES {
        return Err(AdapterRuntimeError::BatchBytes);
    }
    Ok(shown)
}

fn text(shown: String) -> Result<NormalizedPayload, AdapterRuntimeError> {
    Ok(NormalizedPayload::Text {
        text: SafeText::new("text", shown).or_frame()?,
        phase: None,
    })
}

fn thought(shown: String) -> Result<NormalizedPayload, AdapterRuntimeError> {
    Ok(NormalizedPayload::ThoughtSummary {
        summary: SafeText::new("thoughtSummary", shown).or_frame()?,
        duration_ms: None,
        estimated_tokens: None,
    })
}

pub(super) fn ended(outcome: TurnState) -> ItemLifecycle {
    match outcome {
        TurnState::Completed => ItemLifecycle::Completed,
        TurnState::Failed => ItemLifecycle::Failed,
        _ => ItemLifecycle::Cancelled,
    }
}

impl PiRuntime {
    pub(in crate::runtime) fn whole_unfinished_replies(
        &mut self,
    ) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        let Some(turn) = self.active_turn.as_mut() else {
            return Ok(Vec::new());
        };
        let mut replies = Vec::new();
        if let Some(reply) = turn.text.take() {
            let (id, shown) = reply.close()?;
            replies.push((id, text(shown)?));
        }
        if let Some(reply) = turn.thought.take() {
            let (id, shown) = reply.close()?;
            replies.push((id, thought(shown)?));
        }
        replies
            .into_iter()
            .map(|(id, payload)| self.item(id, ItemLifecycle::Streaming, None, payload))
            .collect()
    }

    fn text_item(
        &self,
        (id, shown): (ExternalId, String),
        lifecycle: ItemLifecycle,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        if shown.is_empty() {
            return Ok(AdapterEvent::Absorbed);
        }
        self.item(id, lifecycle, None, text(shown)?)
    }

    pub(super) fn start_text(
        &mut self,
        id: Option<String>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = match id {
            Some(id) => external("piItemId", id)?,
            None => self.next_local_item("text")?,
        };
        let turn = self.active_turn.as_mut().or_operation()?;
        match turn.text.replace(OpenReply::new(id)) {
            Some(open) => self.text_item(open.close()?, ItemLifecycle::Completed),
            None => Ok(AdapterEvent::Absorbed),
        }
    }

    pub(super) fn append_text(&mut self, delta: &str) -> Result<AdapterEvent, AdapterRuntimeError> {
        let open = self.active_turn.as_mut().or_operation()?.text.as_mut();
        let shown = open.or_operation()?.push(delta);
        let shown = shown.inspect_err(|_| self.poisoned = true)?;
        self.text_item(shown, ItemLifecycle::Streaming)
    }

    pub(super) fn complete_text(
        &mut self,
        id: Option<String>,
        outcome: TurnState,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = id.map(|id| external("piItemId", id)).transpose()?;
        let turn = self.active_turn.as_mut().or_operation()?;
        let open = turn
            .text
            .take_if(|open| id.is_none_or(|id| id == open.id))
            .or_operation()?;
        self.text_item(open.close()?, ended(outcome))
    }

    pub(super) fn start_thought(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self.next_local_item("thought")?;
        let turn = self.active_turn.as_mut().or_operation()?;
        if turn.thought.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        turn.thought = Some(OpenReply::new(id.clone()));
        self.item(id, ItemLifecycle::Started, None, thought(String::new())?)
    }

    pub(super) fn append_thought(
        &mut self,
        delta: &str,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        if self.active_turn.as_ref().or_operation()?.thought.is_none() {
            self.start_thought()?;
        }
        let open = self.active_turn.as_mut().or_operation()?.thought.as_mut();
        let shown = open.or_operation()?.push(delta);
        let (id, shown) = shown.inspect_err(|_| self.poisoned = true)?;
        self.item(id, ItemLifecycle::Streaming, None, thought(shown)?)
    }

    pub(super) fn complete_thought(
        &mut self,
        outcome: TurnState,
    ) -> Result<Option<AdapterEvent>, AdapterRuntimeError> {
        let Some(open) = self.active_turn.as_mut().or_operation()?.thought.take() else {
            return Ok(None);
        };
        let (id, shown) = open.close()?;
        self.item(id, ended(outcome), None, thought(shown)?)
            .map(Some)
    }
}
