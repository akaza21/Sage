//! Zero-query capture of committed streaming text/thought updates during adapter batch commit.

use sage_acp_protocol::{
    contract::{EntityRevision, SageItemId, SageTurnId},
    intent::NormalizedPayload,
    lifecycle::ItemLifecycle,
};

use crate::store::{ItemIngressCommand, MutationDisposition, item_ingress::ItemIngressMutation};

/// Payload kind for a committed streaming text update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommittedStreamTextKind {
    AssistantText,
    ThoughtSummary,
}

/// Full committed text snapshot of one live streaming item in an adapter batch.
///
/// Captured directly from the in-memory `ItemIngressCommand` on commit with zero
/// extra SQLite reads, only when a `chat_stream_delta`-capable client is viewing
/// the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedStreamText {
    pub turn_id: SageTurnId,
    pub item_id: SageItemId,
    pub kind: CommittedStreamTextKind,
    pub item_revision: EntityRevision,
    pub full_text: String,
}

/// Per-batch accumulator tracking whether every applied mutation in a batch was
/// an in-place streaming update to an existing primary `Text` or `ThoughtSummary`.
#[derive(Debug, Default)]
pub(super) struct StreamDeltaCapture {
    enabled: bool,
    all_pure_streaming_updates: bool,
    updates: Vec<CommittedStreamText>,
}

impl StreamDeltaCapture {
    pub(super) fn for_batch(chat_id: &str, event_count: usize, user_cancelled: bool) -> Self {
        let enabled = sage_acp_core::visibility::has_stream_delta_subscriber(chat_id);
        Self {
            enabled,
            all_pure_streaming_updates: enabled && !user_cancelled && event_count > 0,
            updates: Vec::new(),
        }
    }

    pub(super) fn mark_non_delta(&mut self) {
        self.all_pure_streaming_updates = false;
    }

    pub(super) fn record_item(
        &mut self,
        command: &ItemIngressCommand,
        mutation: &ItemIngressMutation,
    ) {
        if !self.enabled {
            return;
        }
        if mutation.entity.disposition != MutationDisposition::Applied {
            return;
        }
        let Some((kind, text)) = streaming_text_payload(command) else {
            self.all_pure_streaming_updates = false;
            return;
        };
        if mutation.entity.revision == EntityRevision::ZERO {
            // New item: GPUI does not hold this item yet and must fetch via LoadChatPage,
            // while the runtime still seeds its baseline text for the next streaming chunk.
            self.all_pure_streaming_updates = false;
        }
        self.updates.push(CommittedStreamText {
            turn_id: command.turn_id.clone(),
            item_id: mutation.item_id.clone(),
            kind,
            item_revision: mutation.entity.revision,
            full_text: text.to_owned(),
        });
    }

    pub(super) fn finish(
        self,
        batch_applied: bool,
        turn_terminal: bool,
    ) -> (Vec<CommittedStreamText>, bool) {
        let text_delta_only = self.enabled
            && batch_applied
            && !turn_terminal
            && self.all_pure_streaming_updates
            && !self.updates.is_empty();
        (self.updates, text_delta_only)
    }
}

fn streaming_text_payload(command: &ItemIngressCommand) -> Option<(CommittedStreamTextKind, &str)> {
    if command.activity_id.is_some() || command.lifecycle != ItemLifecycle::Streaming {
        return None;
    }
    match &command.payload {
        NormalizedPayload::Text { text, .. } => {
            Some((CommittedStreamTextKind::AssistantText, text.as_str()))
        }
        NormalizedPayload::ThoughtSummary {
            summary,
            duration_ms: None,
            estimated_tokens: None,
        } => Some((CommittedStreamTextKind::ThoughtSummary, summary.as_str())),
        _ => None,
    }
}
