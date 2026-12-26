use serde_json::{Map, Value};

use crate::state::ExternalKind;
use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, TerminalUpdate, ToolState},
};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode,
    support::{expect_thread_and_turn, identity},
};

pub(super) fn thread_compacted(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    if adapter.turn_is_terminal(turn) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let Some(ordinal) = adapter.record_compaction(turn, true) else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let external = format!("thread-compacted-{ordinal}");
    completed_item(
        adapter,
        turn,
        &external,
        None,
        NormalizedPayload::CompactionNotice,
    )
}

/// Reports something Codex tells once, as an item that is already finished.
pub(super) fn completed_item(
    adapter: &mut CodexAdapter,
    turn: &str,
    external: &str,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
) -> Result<IngressDisposition, IngressError> {
    let lifecycle = ItemLifecycle::Completed;
    if adapter
        .accept_item_terminal(turn, external, lifecycle)
        .map_err(identity)?
        != TerminalUpdate::Apply
    {
        return Ok(IngressDisposition::DuplicateTerminal);
    }
    Ok(IncomingEvent::Item {
        id: adapter
            .scoped_in_turn(ExternalKind::Item, turn, external)
            .map_err(identity)?,
        lifecycle,
        tool_state,
        payload,
        update_mode: ItemUpdateMode::Replace,
    }
    .into())
}
