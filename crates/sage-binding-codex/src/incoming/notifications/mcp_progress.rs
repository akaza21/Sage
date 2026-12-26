use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::SafeText,
    intent::TOOL_PROGRESS_BYTES,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::super::{
    CodexAdapter, IngressDisposition, IngressError,
    support::{expect_thread_and_turn, text},
    unprojected,
};
use super::items::current_item;
use super::status_line::status_line;

pub(super) fn mcp_tool_progress(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    let external = text(params, "itemId", 512)?;
    let Some(message) = params
        .text("message")
        .filter(|value| value.len() <= LIMITS.wire.frame_bytes as usize && !value.contains('\0'))
    else {
        return unprojected("item/mcpToolCall/progress");
    };
    if adapter.turn_is_terminal(turn) || adapter.item_is_terminal(turn, external) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let progress = status_line(message, TOOL_PROGRESS_BYTES)
        .map(|line| SafeText::new("mcpProgress", line))
        .transpose()?;
    let Some(payload) = adapter.report_mcp_tool_progress(turn, external, progress) else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let state = Some(ToolState::InProgress);
    let lifecycle = ItemLifecycle::Streaming;
    Ok(current_item(adapter, turn, external, lifecycle, state, payload)?.into())
}
