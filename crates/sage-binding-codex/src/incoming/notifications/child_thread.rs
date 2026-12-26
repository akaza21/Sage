use sage_acp_core::{MessageFields, TRUNCATED_PAYLOAD_SUFFIX};
use serde_json::{Map, Value};

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_core::text::clip_utf8;

use super::super::{files_to_approve, support::text, unprojected};
use super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ResourceMapper, normalize_item,
};
use crate::child_transcript::ChildTranscriptError;

pub(in crate::incoming) const CHILD_ITEM_KINDS: [&str; 10] = [
    "commandExecution",
    "fileChange",
    "reasoning",
    "agentMessage",
    "userMessage",
    "mcpToolCall",
    "webSearch",
    "plan",
    "imageView",
    "collabAgentToolCall",
];

pub(super) fn native_id(
    item: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<Option<ExternalId>, IngressError> {
    if item.text("type") != Some("subAgentActivity") {
        return Ok(None);
    }
    let Some(child) = item
        .text("agentThreadId")
        .filter(|value| !value.is_empty() && value.len() <= 512 && !value.contains('\0'))
    else {
        return Ok(None);
    };
    if child == text(params, "threadId", 512)? {
        return Err(IngressError::Identity);
    }
    Ok(Some(ExternalId::new("childThreadId", child)?))
}

pub(in crate::incoming) fn note_files_to_approve<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    method: &str,
    mapper: &M,
) {
    if let Some(item) = params.object("item")
        && item.text("type") == Some("fileChange")
        && let (Ok(thread), Ok(id)) = (text(params, "threadId", 512), text(item, "id", 512))
    {
        let files = (method == "item/started")
            .then(|| files_to_approve(item, &mapper.lexical_roots()))
            .flatten();
        adapter.note_files_awaiting_approval(thread, id, files);
    }
}

pub(in crate::incoming) fn item_event<M: ResourceMapper + ?Sized>(
    params: &Map<String, Value>,
    method: &str,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let ids = (
        id(params, "threadId"),
        id(params, "turnId"),
        params.object("item"),
    );
    let (Some(child_thread_id), Some(child_turn_id), Some(item)) = ids else {
        return unprojected(method);
    };
    let Some(item_id) = id(item, "id") else {
        return unprojected(method);
    };
    let kind = item.text("type").unwrap_or_default();
    if !CHILD_ITEM_KINDS.contains(&kind) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let requested = if method == "item/completed" {
        ItemLifecycle::Completed
    } else {
        ItemLifecycle::Started
    };
    let normalized = if kind == "userMessage" {
        let payload = match crate::normalize_child_user_message(item) {
            Err(ChildTranscriptError::Capacity) => clipped_child_user_message(item),
            payload => payload.ok(),
        };
        payload
            .map(|payload| Some((payload, None, None)))
            .ok_or(IngressError::Malformed)
    } else {
        normalize_item(item, requested, mapper)
    };
    let (payload, tool_state, terminal) = match normalized {
        Ok(Some(normalized)) => normalized,
        Ok(None) => return Ok(IngressDisposition::IgnoredLate),
        Err(IngressError::Malformed) => return unprojected(method),
        Err(error) => return Err(error),
    };
    Ok(IncomingEvent::ChildLiveItem {
        child_thread_id,
        child_turn_id,
        item_id,
        role: match kind {
            "userMessage" => Some(ChildTextRole::User),
            "agentMessage" => Some(ChildTextRole::Assistant),
            _ => None,
        },
        lifecycle: terminal.unwrap_or(requested),
        tool_state,
        payload,
    }
    .into())
}

pub(in crate::incoming) fn turn_completed(
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    turn_status(params).map_or_else(|| unprojected("turn/completed"), |event| Ok(event.into()))
}

fn turn_status(params: &Map<String, Value>) -> Option<IncomingEvent> {
    let turn = params.object("turn")?;
    Some(IncomingEvent::ChildTurnStatus {
        child_thread_id: id(params, "threadId")?,
        child_turn_id: id(turn, "id")?,
        status: match turn.text("status")? {
            "completed" => TurnState::Completed,
            "interrupted" => TurnState::Interrupted,
            "failed" => TurnState::Failed,
            _ => return None,
        },
    })
}

fn id(object: &Map<String, Value>, key: &'static str) -> Option<ExternalId> {
    ExternalId::new(key, text(object, key, 512).ok()?).ok()
}

fn clipped_child_user_message(item: &Map<String, Value>) -> Option<NormalizedPayload> {
    const MAX_CLIPPED_USER_BYTES: usize = 16_000;
    let chunks = item
        .list("content")?
        .iter()
        .take(64)
        .filter(|part| part.text("type") == Some("text"))
        .filter_map(|part| part.text("text").filter(|chunk| !chunk.contains('\0')));
    let mut clipped = String::new();
    for chunk in chunks {
        if !clipped.is_empty() && clipped.len() < MAX_CLIPPED_USER_BYTES {
            clipped.push('\n');
        }
        let shown = clip_utf8(chunk, MAX_CLIPPED_USER_BYTES.saturating_sub(clipped.len()));
        clipped.push_str(shown);
        if shown.len() < chunk.len() {
            break;
        }
    }
    if !clipped.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
        clipped.push_str(TRUNCATED_PAYLOAD_SUFFIX);
    }
    tracing::warn!("Clipped oversized Codex child userMessage content to keep session alive");
    Some(NormalizedPayload::Text {
        text: SafeText::new("text", clipped).ok()?,
        phase: None,
    })
}
