use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode, command_row,
    support::{expect_thread_and_turn, text},
    unprojected,
};
use super::items::current_item;
use crate::state::ExternalKind;
use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload, lifecycle::ItemLifecycle};
use sage_core::limits::LIMITS;

pub(super) enum DeltaKind {
    Text,
    Thought,
    Plan,
}

fn open_item<'a>(
    adapter: &CodexAdapter,
    params: &'a Map<String, Value>,
) -> Result<Option<(&'a str, &'a str)>, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    if adapter.turn_is_terminal(turn) {
        return Ok(None);
    }
    let external = text(params, "itemId", 512)?;
    Ok((!adapter.item_is_terminal(turn, external)).then_some((turn, external)))
}

pub(super) fn summary_part_added(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    match params.number("summaryIndex") {
        None => {
            expect_thread_and_turn(adapter, params)?;
            unprojected("item/reasoning/summaryPartAdded")
        }
        Some(0) => {
            expect_thread_and_turn(adapter, params)?;
            Ok(IngressDisposition::IgnoredLate)
        }
        Some(_) => delta_event(adapter, params, DeltaKind::Thought, Some("\n\n")),
    }
}

pub(super) fn command_output_delta(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some((turn, external)) = open_item(adapter, params)? else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let delta = params
        .text("delta")
        .filter(|value| value.len() <= LIMITS.wire.frame_bytes as usize && !value.contains('\0'))
        .ok_or(IngressError::Malformed)?;
    let command = adapter.append_command_output_delta(turn, external, delta)?;
    let (payload, tool_state, _) = command_row(&command.next, command.status, command.output)?;
    let lifecycle = ItemLifecycle::Streaming;
    let event = current_item(adapter, turn, external, lifecycle, tool_state, payload)?;
    adapter.commit_command_item(turn, external, command.next)?;
    Ok(event.into())
}

pub(super) fn delta_event(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
    kind: DeltaKind,
    literal: Option<&str>,
) -> Result<IngressDisposition, IngressError> {
    let Some((turn, external)) = open_item(adapter, params)? else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let value = match literal {
        Some(literal) => literal,
        None => text(params, "delta", 262_144)?,
    };
    let payload = match kind {
        DeltaKind::Text => NormalizedPayload::Text {
            text: SafeText::new("text", value)?,
            phase: None,
        },
        DeltaKind::Thought => NormalizedPayload::ThoughtSummary {
            summary: SafeText::new("summary", value)?,
            duration_ms: None,
            estimated_tokens: None,
        },
        DeltaKind::Plan => NormalizedPayload::Plan {
            summary: SafeText::new("plan", value)?,
        },
    };
    Ok(IncomingEvent::Item {
        id: adapter.scoped_in_turn(ExternalKind::Item, turn, external)?,
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload,
        update_mode: ItemUpdateMode::Append,
    }
    .into())
}
