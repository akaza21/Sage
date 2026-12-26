use super::super::items::normalize_file_changes;
use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode, ResourceMapper,
    asked_in_message, command_row, files_to_approve, normalize_item,
    support::{expect_thread_and_turn, text},
};
use super::{child_thread, provisional};
use crate::state::{ExternalKind, ScopedExternalId};
use sage_acp_core::MessageFields;
use sage_acp_protocol::{
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TerminalUpdate, ToolState},
};
use serde_json::{Map, Value};

pub(super) fn current_item(
    adapter: &CodexAdapter,
    turn: &str,
    external: &str,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
) -> Result<IncomingEvent, IngressError> {
    let id = adapter.scoped_in_turn(ExternalKind::Item, turn, external)?;
    Ok(own_or_child(id, None, lifecycle, tool_state, payload))
}

fn own_or_child(
    id: ScopedExternalId,
    child: Option<&ExternalId>,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
) -> IncomingEvent {
    match child {
        Some(child) => IncomingEvent::ChildThreadItem {
            id,
            lifecycle,
            payload,
            child_thread_id: child.clone(),
        },
        None => IncomingEvent::Item {
            id,
            lifecycle,
            tool_state,
            payload,
            update_mode: ItemUpdateMode::Replace,
        },
    }
}

fn already_ended(
    adapter: &mut CodexAdapter,
    turn: &str,
    external: &str,
    lifecycle: ItemLifecycle,
) -> Result<bool, IngressError> {
    if !lifecycle.is_terminal() {
        return Ok(false);
    }
    match adapter.accept_item_terminal(turn, external, lifecycle)? {
        TerminalUpdate::NoOp => Ok(true),
        TerminalUpdate::Conflict => Err(IngressError::TerminalConflict),
        TerminalUpdate::Apply => Ok(false),
    }
}

pub(super) fn item_event<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    requested: ItemLifecycle,
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    if adapter.has_provisional_turn() {
        return provisional::verify_first_user_message(adapter, params, requested);
    }
    let turn = expect_thread_and_turn(adapter, params)?;
    let item = params.object("item").ok_or(IngressError::Malformed)?;
    let external = text(item, "id", 512)?;
    let ended = requested.is_terminal();
    if adapter.turn_is_terminal(turn) && !adapter.item_is_terminal(turn, external) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let kind = item.text("type");
    if kind == Some("fileChange")
        && (ended
            || item
                .list("changes")
                .is_some_and(|changes| !changes.is_empty()))
    {
        return file_change_event(adapter, params, item, requested, mapper);
    }
    let command = (kind == Some("commandExecution"))
        .then(|| adapter.update_command_item(turn, external, item, mapper, declarations, ended))
        .transpose()?;
    let normalized = match &command {
        Some(command) => Some(command_row(
            &command.next,
            command.status,
            command.output.clone(),
        )?),
        None => normalize_item(item, requested, mapper)?,
    };
    let Some((mut payload, tool_state, terminal)) = normalized else {
        return Ok(IngressDisposition::Events(vec![]));
    };
    let lifecycle = terminal.unwrap_or(requested);
    if already_ended(adapter, turn, external, lifecycle)? {
        return Ok(IngressDisposition::DuplicateTerminal);
    }
    if matches!(payload, NormalizedPayload::CompactionNotice)
        && adapter.record_compaction(turn, false).is_none()
    {
        return Ok(IngressDisposition::IgnoredLate);
    }
    if let Some(command) = command {
        if let (Some(process), Some(thread)) = (item.text("processId"), params.text("threadId")) {
            sage_acp_core::remember(
                thread,
                process,
                sage_acp_core::OutputSource::CommandItem {
                    external_item_id: external.to_owned(),
                },
            );
        }
        if lifecycle.is_terminal() {
            adapter.remove_command_item(external);
        } else {
            adapter.commit_command_item(turn, external, command.next)?;
        }
    }
    let child = child_thread::native_id(item, params)?;
    if let Some(child) = &child {
        adapter.learn_bound_child(child.as_str());
    }
    adapter.enrich_subagent_payload(&mut payload);
    adapter.learn_child_threads(&payload);
    if kind == Some("mcpToolCall") {
        if lifecycle.is_terminal() || tool_state != Some(ToolState::InProgress) {
            adapter.forget_running_mcp_tool(external);
        } else {
            adapter.track_running_mcp_tool(turn, external, &payload);
        }
    }
    let mut events = match item.get("questions") {
        Some(questions) if child.is_none() => asked_in_message(adapter, turn, external, questions)?,
        _ => Vec::new(),
    };
    let id = adapter.scoped_in_turn(ExternalKind::Item, turn, external)?;
    events.push(own_or_child(
        id,
        child.as_ref(),
        lifecycle,
        tool_state,
        payload,
    ));
    Ok(IngressDisposition::Events(events))
}

fn file_change_event<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    item: &Map<String, Value>,
    requested: ItemLifecycle,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let turn = expect_thread_and_turn(adapter, params)?;
    let external = text(item, "id", 512)?;
    let files = (!requested.is_terminal())
        .then(|| files_to_approve(item, &mapper.lexical_roots()))
        .flatten();
    adapter.note_files_awaiting_approval(text(params, "threadId", 512)?, external, files);
    let entries = normalize_file_changes(item, mapper, requested.is_terminal())?;
    let lifecycle = entries
        .first()
        .and_then(|entry| entry.diff.2)
        .unwrap_or(requested);
    if already_ended(adapter, turn, external, lifecycle)? {
        return Ok(IngressDisposition::DuplicateTerminal);
    }
    let mut events = Vec::with_capacity(entries.len() * 3);
    for (index, entry) in entries.into_iter().enumerate() {
        let (edit_external, diff_external) = match index {
            0 => (format!("{external}:edit"), external.to_owned()),
            _ => (
                format!("{external}:edit:{index}"),
                format!("{external}:file:{index}"),
            ),
        };
        if let Some((payload, tool_state, terminal)) = entry.edit_tool
            && let Ok(id) = adapter.scoped_in_turn(ExternalKind::Item, turn, &edit_external)
        {
            let lifecycle = terminal.unwrap_or(requested);
            events.push(own_or_child(id, None, lifecycle, tool_state, payload));
        }
        let (payload, tool_state, terminal) = entry.diff;
        let lifecycle = terminal.unwrap_or(requested);
        let id = adapter.scoped_in_turn(ExternalKind::Item, turn, &diff_external)?;
        let pair = entry.pair.map(|pair| IncomingEvent::FilePair {
            id: id.clone(),
            old_text: pair.old_text,
            new_text: pair.new_text,
        });
        events.push(own_or_child(id, None, lifecycle, tool_state, payload));
        events.extend(pair);
    }
    Ok(IngressDisposition::Events(events))
}
